use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;

use crate::InputSyntax;

const MEMORY_LOG_GROWTH_BYTES: usize = 64 * 1024;
const MEMORY_LOG_INPUT_INTERVAL: usize = 256;
const STORE_ENTRY_ESTIMATE: usize =
    std::mem::size_of::<(Arc<str>, i64)>() + std::mem::size_of::<(i64, Arc<str>)>();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompletionConfig {
    pub min_word_graphemes: usize,
    /// Maximum number of preceding words used for sequence ranking; 0 disables it.
    pub max_sequence_words: usize,
}

impl Default for CompletionConfig {
    fn default() -> Self {
        Self {
            min_word_graphemes: 3,
            max_sequence_words: 4,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionCandidate {
    /// Byte range in the original request text to replace.
    pub range: Range<usize>,
    /// Full replacement text for that range (the candidate spelling/line).
    pub text: String,
    /// Higher is better; only comparable within the same ranked set.
    pub score: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompletionSet {
    /// Word candidates ranked by score, highest first.
    pub words: Vec<CompletionCandidate>,
    /// Line candidates ranked by score, highest first.
    pub lines: Vec<CompletionCandidate>,
}

#[derive(Clone, Debug)]
pub struct CompletionRequest<'a> {
    pub text: &'a str,
    pub cursor: usize,
    pub syntax: &'a InputSyntax,
    /// Maximum candidates returned in each set.
    pub limit_per_set: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Completer {
    config: CompletionConfig,
    words: LearnedStore,
    lines: LearnedStore,
    sequences: WordSequenceIndex,
    next_score: i64,
    inputs_since_memory_log: usize,
    unlogged_memory_growth: usize,
}

impl Completer {
    pub fn new(config: CompletionConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    pub fn reset(&mut self) {
        let previous = self.memory_stats();
        self.words = LearnedStore::default();
        self.lines = LearnedStore::default();
        self.sequences = WordSequenceIndex::default();
        self.next_score = 0;
        self.inputs_since_memory_log = 0;
        self.unlogged_memory_growth = 0;
        if previous.estimated_bytes > 0 {
            emit_memory("reset", previous);
        }
    }

    pub fn learn_input(&mut self, input_line: &str, syntax: &InputSyntax) {
        let growth = self.learn_input_inner(input_line, syntax);
        if growth == 0 && input_line.trim().is_empty() {
            return;
        }
        self.inputs_since_memory_log = self.inputs_since_memory_log.saturating_add(1);
        self.unlogged_memory_growth = self.unlogged_memory_growth.saturating_add(growth);
        if self.unlogged_memory_growth >= MEMORY_LOG_GROWTH_BYTES
            || self.inputs_since_memory_log >= MEMORY_LOG_INPUT_INTERVAL
        {
            self.log_memory("incremental");
            self.inputs_since_memory_log = 0;
            self.unlogged_memory_growth = 0;
        }
    }

    fn learn_input_inner(&mut self, input_line: &str, syntax: &InputSyntax) -> usize {
        if input_line.trim().is_empty() {
            return 0;
        }
        let line_score = self.bump_score();
        let (_, line_added) = self.lines.learn(input_line, line_score);
        let mut growth = if line_added {
            input_line.len().saturating_add(STORE_ENTRY_ESTIMATE)
        } else {
            0
        };
        let max_sequence_words = self.config.max_sequence_words;
        for fragment in syntax.fragment_ranges(input_line) {
            let fragment_text = &input_line[fragment];
            let mut preceding: Vec<&str> = Vec::with_capacity(max_sequence_words);
            for word in syntax.words(fragment_text) {
                let score = self.bump_score();
                let (word_key, word_added) = self.words.learn(word, score);
                if word_added {
                    growth = growth.saturating_add(word.len().saturating_add(STORE_ENTRY_ESTIMATE));
                }
                if max_sequence_words > 0 {
                    growth = growth.saturating_add(learn_sequence_path(
                        &mut self.sequences.root,
                        &preceding,
                        &word_key,
                        score,
                    ));
                    if preceding.len() < max_sequence_words {
                        preceding.push(word);
                    }
                }
            }
        }
        growth
    }

    pub fn learn_word(&mut self, word: &str) {
        if word.trim().is_empty() {
            return;
        }
        let score = self.bump_score();
        let _ = self.words.learn(word, score);
    }

    pub fn learn_history<I, S>(&mut self, lines: I, syntax: &InputSyntax)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for line in lines {
            let _ = self.learn_input_inner(line.as_ref(), syntax);
        }
        self.log_memory("history");
        self.inputs_since_memory_log = 0;
        self.unlogged_memory_growth = 0;
    }

    pub fn complete(&self, request: CompletionRequest<'_>) -> CompletionSet {
        let mut set = CompletionSet::default();
        if request.cursor > request.text.len() || !request.text.is_char_boundary(request.cursor) {
            return set;
        }

        if let Some(range) = request.syntax.token_range(request.text, request.cursor) {
            set.words = self.word_completions(
                request.text,
                request.cursor,
                &request.text[range.clone()],
                range,
                request.syntax,
                request.limit_per_set,
            );
        } else {
            set.words = self.trailing_space_word_completions(
                request.text,
                request.cursor,
                request.syntax,
                request.limit_per_set,
            );
        }

        if request.cursor == request.text.len() && !request.text.trim().is_empty() {
            set.lines = self.lines.matches(
                request.text,
                None,
                0..request.text.len(),
                request.limit_per_set,
            );
        }

        set
    }

    fn word_completions(
        &self,
        text: &str,
        cursor: usize,
        query: &str,
        range: Range<usize>,
        syntax: &InputSyntax,
        limit: usize,
    ) -> Vec<CompletionCandidate> {
        if limit == 0 {
            return Vec::new();
        }
        let folded_query = query.to_lowercase();
        let mut evidence: HashMap<String, (String, WordEvidence)> = HashMap::new();
        let max_sequence_words = self.config.max_sequence_words;
        if max_sequence_words > 0
            && let Some(fragment) = syntax.fragment_range(text, cursor)
            && let Some(before) = text.get(fragment.start..range.start)
        {
            let mut node = &self.sequences.root;
            for (index, word) in syntax.words(before).take(max_sequence_words).enumerate() {
                let Some(child) = node.child(word) else {
                    break;
                };
                node = child;
                let depth = index + 1;
                for (score, candidate) in node.candidates.matching_entries(&folded_query, None) {
                    let word_score = self.words.score_of(candidate).unwrap_or(0);
                    let next = WordEvidence {
                        sequence_length: depth,
                        sequence_score: score,
                        word_score,
                    };
                    let key = folded_word(candidate).into_owned();
                    evidence
                        .entry(key)
                        .and_modify(|(text, existing)| {
                            if depth > existing.sequence_length
                                || (depth == existing.sequence_length
                                    && score > existing.sequence_score)
                            {
                                *text = candidate.to_owned();
                                *existing = next;
                            }
                        })
                        .or_insert_with(|| (candidate.to_owned(), next));
                }
            }
        }

        for candidate in self.words.matches(
            query,
            Some(self.config.min_word_graphemes),
            range.clone(),
            usize::MAX,
        ) {
            let key = folded_word(&candidate.text).into_owned();
            if let Some((_, existing)) = evidence.get_mut(&key) {
                existing.word_score = existing.word_score.max(candidate.score);
            } else {
                evidence.insert(
                    key,
                    (
                        candidate.text,
                        WordEvidence {
                            sequence_length: 0,
                            sequence_score: 0,
                            word_score: candidate.score,
                        },
                    ),
                );
            }
        }

        let mut ordered: Vec<(String, WordEvidence)> = evidence
            .into_iter()
            .map(|(_, (text, evidence))| (text, evidence))
            .collect();
        ordered.sort_by(|(left_text, left), (right_text, right)| {
            right
                .sequence_length
                .cmp(&left.sequence_length)
                .then_with(|| right.sequence_score.cmp(&left.sequence_score))
                .then_with(|| right.word_score.cmp(&left.word_score))
                .then_with(|| left_text.cmp(right_text))
        });
        let total = ordered.len().min(limit);
        ordered
            .into_iter()
            .take(limit)
            .enumerate()
            .map(|(index, (text, _))| CompletionCandidate {
                range: range.clone(),
                text,
                score: (total - index) as i64,
            })
            .collect()
    }

    fn trailing_space_word_completions(
        &self,
        text: &str,
        cursor: usize,
        syntax: &InputSyntax,
        limit: usize,
    ) -> Vec<CompletionCandidate> {
        if limit == 0
            || self.config.max_sequence_words == 0
            || cursor != text.len()
            || !text.chars().next_back().is_some_and(char::is_whitespace)
        {
            return Vec::new();
        }
        let Some(fragment) = syntax.raw_fragment_range(text, cursor) else {
            return Vec::new();
        };
        let Some(segment) = text.get(fragment.start..cursor) else {
            return Vec::new();
        };
        let words: Vec<&str> = syntax.words(segment).collect();
        if words.is_empty() || words.len() > self.config.max_sequence_words {
            return Vec::new();
        }
        let mut node = &self.sequences.root;
        for word in words {
            let Some(child) = node.child(word) else {
                return Vec::new();
            };
            node = child;
        }
        let mut seen = HashSet::new();
        let candidates: Vec<_> = node
            .next_words
            .matching_entries("", None)
            .filter(|(_, text)| seen.insert(folded_word(text).into_owned()))
            .take(limit)
            .collect();
        let total = candidates.len();
        candidates
            .into_iter()
            .enumerate()
            .map(|(index, (_, text))| CompletionCandidate {
                range: cursor..cursor,
                text: text.to_owned(),
                score: (total - index) as i64,
            })
            .collect()
    }

    fn memory_stats(&self) -> CompletionMemoryStats {
        let word_entries = self.words.entries();
        let word_text_bytes = self.words.text_bytes();
        let line_entries = self.lines.entries();
        let line_text_bytes = self.lines.text_bytes();
        let (sequence_nodes, sequence_candidates, sequence_key_bytes) =
            self.sequences.memory_counts();
        let estimated_bytes = line_text_bytes
            .saturating_add(line_entries.saturating_mul(STORE_ENTRY_ESTIMATE))
            .saturating_add(word_text_bytes)
            .saturating_add(word_entries.saturating_mul(STORE_ENTRY_ESTIMATE))
            .saturating_add(sequence_nodes.saturating_mul(std::mem::size_of::<SequenceNode>()))
            .saturating_add(sequence_candidates.saturating_mul(STORE_ENTRY_ESTIMATE))
            .saturating_add(sequence_key_bytes);
        CompletionMemoryStats {
            estimated_bytes,
            word_entries,
            word_text_bytes,
            line_entries,
            line_text_bytes,
            sequence_nodes,
            sequence_candidates,
            sequence_key_bytes,
            max_sequence_words: self.config.max_sequence_words,
        }
    }

    fn log_memory(&self, phase: &'static str) {
        let stats = self.memory_stats();
        if stats.estimated_bytes > 0 {
            emit_memory(phase, stats);
        }
    }

    fn bump_score(&mut self) -> i64 {
        self.next_score = self.next_score.saturating_add(1);
        self.next_score
    }
}

#[derive(Clone, Debug, Default)]
struct LearnedStore {
    by_text: HashMap<Arc<str>, i64>,
    by_score: BTreeMap<i64, Arc<str>>,
}

impl LearnedStore {
    fn learn(&mut self, text: &str, score: i64) -> (Arc<str>, bool) {
        if let Some((key, old_score)) = self.by_text.get_key_value(text) {
            let key = Arc::clone(key);
            let old_score = *old_score;
            self.by_text.insert(Arc::clone(&key), score);
            self.by_score.remove(&old_score);
            self.by_score.insert(score, Arc::clone(&key));
            return (key, false);
        }
        let key: Arc<str> = Arc::from(text);
        self.by_text.insert(Arc::clone(&key), score);
        self.by_score.insert(score, Arc::clone(&key));
        (key, true)
    }

    fn learn_arc(&mut self, key: Arc<str>, score: i64) -> bool {
        if let Some((existing, old_score)) = self.by_text.get_key_value(key.as_ref()) {
            let existing = Arc::clone(existing);
            let old_score = *old_score;
            self.by_text.insert(Arc::clone(&existing), score);
            self.by_score.remove(&old_score);
            self.by_score.insert(score, existing);
            return false;
        }
        self.by_text.insert(Arc::clone(&key), score);
        self.by_score.insert(score, key);
        true
    }

    fn score_of(&self, text: &str) -> Option<i64> {
        self.by_text.get(text).copied()
    }

    fn entries(&self) -> usize {
        self.by_text.len()
    }

    fn text_bytes(&self) -> usize {
        self.by_text.keys().map(|text| text.len()).sum()
    }

    fn matches(
        &self,
        query: &str,
        min_graphemes: Option<usize>,
        range: Range<usize>,
        limit: usize,
    ) -> Vec<CompletionCandidate> {
        if limit == 0 {
            return Vec::new();
        }
        let folded_query = query.to_lowercase();
        let mut seen = HashSet::new();
        self.matching_entries(&folded_query, min_graphemes)
            .filter(|(_, text)| seen.insert(folded_word(text).into_owned()))
            .take(limit)
            .map(|(score, text)| CompletionCandidate {
                range: range.clone(),
                text: text.to_string(),
                score,
            })
            .collect()
    }

    fn matching_entries<'a>(
        &'a self,
        folded_query: &'a str,
        min_graphemes: Option<usize>,
    ) -> impl Iterator<Item = (i64, &'a str)> + 'a {
        self.by_score.iter().rev().filter_map(move |(score, text)| {
            let matches = min_graphemes
                .is_none_or(|minimum| text.graphemes(true).count() >= minimum)
                && is_strict_prefix_insensitive(folded_query, text);
            matches.then_some((*score, text.as_ref()))
        })
    }
}

fn is_strict_prefix_insensitive(folded_query: &str, candidate: &str) -> bool {
    let folded_candidate = candidate.to_lowercase();
    folded_candidate.starts_with(folded_query) && folded_candidate.len() > folded_query.len()
}

#[derive(Clone, Debug, Default)]
struct WordSequenceIndex {
    root: SequenceNode,
}

#[derive(Clone, Debug, Default)]
struct SequenceNode {
    children: HashMap<String, SequenceNode>,
    candidates: LearnedStore,
    next_words: LearnedStore,
}

impl SequenceNode {
    fn child(&self, word: &str) -> Option<&Self> {
        let key = folded_word(word);
        self.children.get(key.as_ref())
    }
}

impl WordSequenceIndex {
    fn memory_counts(&self) -> (usize, usize, usize) {
        let mut nodes = 0;
        let mut candidates = 0;
        let mut key_bytes = 0;
        let mut stack = vec![&self.root];
        while let Some(node) = stack.pop() {
            for (key, child) in &node.children {
                nodes += 1;
                candidates += child.candidates.entries() + child.next_words.entries();
                key_bytes += key.len();
                stack.push(child);
            }
        }
        (nodes, candidates, key_bytes)
    }
}

fn folded_word(word: &str) -> Cow<'_, str> {
    if word.chars().any(char::is_uppercase) {
        Cow::Owned(word.to_lowercase())
    } else {
        Cow::Borrowed(word)
    }
}

fn learn_sequence_path(
    node: &mut SequenceNode,
    preceding: &[&str],
    word: &Arc<str>,
    score: i64,
) -> usize {
    let Some((first, rest)) = preceding.split_first() else {
        return 0;
    };
    let key = folded_word(first);
    let mut growth: usize = 0;
    if !node.children.contains_key(key.as_ref()) {
        growth = growth
            .saturating_add(std::mem::size_of::<SequenceNode>())
            .saturating_add(key.len());
        node.children
            .insert(key.as_ref().to_owned(), SequenceNode::default());
    }
    let child = node
        .children
        .get_mut(key.as_ref())
        .expect("sequence child inserted");
    if child.candidates.learn_arc(Arc::clone(word), score) {
        growth = growth.saturating_add(STORE_ENTRY_ESTIMATE);
    }
    if rest.is_empty() && child.next_words.learn_arc(Arc::clone(word), score) {
        growth = growth.saturating_add(STORE_ENTRY_ESTIMATE);
    }
    growth.saturating_add(learn_sequence_path(child, rest, word, score))
}

#[derive(Clone, Copy, Debug)]
struct WordEvidence {
    sequence_length: usize,
    sequence_score: i64,
    word_score: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CompletionMemoryStats {
    estimated_bytes: usize,
    word_entries: usize,
    word_text_bytes: usize,
    line_entries: usize,
    line_text_bytes: usize,
    sequence_nodes: usize,
    sequence_candidates: usize,
    sequence_key_bytes: usize,
    max_sequence_words: usize,
}

fn emit_memory(phase: &'static str, stats: CompletionMemoryStats) {
    tracing::debug!(
        phase,
        estimated_bytes = stats.estimated_bytes,
        word_entries = stats.word_entries,
        word_text_bytes = stats.word_text_bytes,
        line_entries = stats.line_entries,
        line_text_bytes = stats.line_text_bytes,
        sequence_nodes = stats.sequence_nodes,
        sequence_candidates = stats.sequence_candidates,
        sequence_key_bytes = stats.sequence_key_bytes,
        max_sequence_words = stats.max_sequence_words,
        "completion memory"
    );
}

fn strip_prefix_case_insensitive<'a>(candidate: &'a str, query: &str) -> Option<&'a str> {
    let query = query.to_lowercase();
    let mut folded = String::new();
    for (index, ch) in candidate.char_indices() {
        if folded.len() == query.len() {
            return (folded == query).then_some(&candidate[index..]);
        }
        if folded.len() > query.len() {
            return None;
        }
        for lower in ch.to_lowercase() {
            folded.push(lower);
            if folded.len() > query.len() || !query.starts_with(&folded) {
                return None;
            }
        }
    }
    (folded == query).then(|| &candidate[candidate.len()..])
}

fn common_prefix(candidates: &[CompletionCandidate]) -> String {
    if candidates.is_empty() {
        return String::new();
    }
    let lowered = candidates
        .iter()
        .map(|candidate| candidate.text.to_lowercase())
        .collect::<Vec<_>>();
    let first = &lowered[0];
    let mut prefix = String::new();
    for (index, ch) in first.char_indices() {
        let end = index + ch.len_utf8();
        let candidate_prefix = &first[..end];
        if lowered
            .iter()
            .all(|candidate| candidate.starts_with(candidate_prefix))
        {
            prefix = candidate_prefix.to_owned();
        } else {
            break;
        }
    }
    prefix
}

/// Active completion candidates and the composer range they replace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    candidates: Vec<CompletionCandidate>,
    selected: usize,
    range: Range<usize>,
    original: String,
    started: bool,
    show_ghost_preview: bool,
    show_carousel_preview: bool,
}

impl Completion {
    pub(crate) fn new(candidates: Vec<CompletionCandidate>, source_text: &str) -> Option<Self> {
        let range = candidates.first()?.range.clone();
        if candidates.iter().any(|candidate| candidate.range != range) {
            return None;
        }
        let original = source_text.get(range.clone())?.to_owned();
        Some(Self {
            candidates,
            selected: 0,
            range,
            original,
            started: false,
            show_ghost_preview: true,
            show_carousel_preview: true,
        })
    }

    pub fn candidates(&self) -> &[CompletionCandidate] {
        &self.candidates
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub(crate) fn started(&self) -> bool {
        self.started
    }

    pub fn original(&self) -> &str {
        &self.original
    }

    pub fn common_prefix(&self) -> String {
        common_prefix(&self.candidates)
    }

    pub fn carousel_visible(&self) -> bool {
        self.show_carousel_preview
    }

    pub(crate) fn set_auto_preview(&mut self, show_ghost: bool, show_carousel: bool) {
        self.show_ghost_preview = show_ghost;
        self.show_carousel_preview = show_carousel;
    }

    pub(crate) fn show_all_preview(&mut self) {
        self.show_ghost_preview = true;
        self.show_carousel_preview = true;
    }

    /// Candidate remainder beyond the currently typed replacement range.
    pub fn preview_suffix(&self, source_text: &str) -> Option<String> {
        if !self.show_ghost_preview {
            return None;
        }
        let current = source_text.get(self.range.clone())?;
        let candidate = &self.candidates.get(self.selected)?.text;
        let suffix = strip_prefix_case_insensitive(candidate, current)?;
        (!suffix.is_empty()).then(|| suffix.to_owned())
    }

    pub fn accept_prefix(&mut self, prefix: &str) -> (Range<usize>, String) {
        let replace = self.range.clone();
        self.range.end = self.range.start + prefix.len();
        (replace, prefix.to_owned())
    }

    pub fn cancel(self) -> (Range<usize>, String) {
        (self.range, self.original)
    }

    /// Select the next candidate, returning the range to replace and its text.
    pub fn select_next(&mut self) -> (Range<usize>, String) {
        if self.started {
            self.selected = (self.selected + 1) % self.candidates.len();
        } else {
            self.started = true;
        }
        self.selected_result()
    }

    /// Select the previous candidate, returning the range to replace and its text.
    pub fn select_previous(&mut self) -> (Range<usize>, String) {
        if self.started {
            self.selected = (self.selected + self.candidates.len() - 1) % self.candidates.len();
        } else {
            self.started = true;
            self.selected = self.candidates.len() - 1;
        }
        self.selected_result()
    }

    fn selected_result(&mut self) -> (Range<usize>, String) {
        let replace = self.range.clone();
        let candidate = self.candidates[self.selected].text.clone();
        self.range.end = self.range.start + candidate.len();
        (replace, candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syntax() -> InputSyntax {
        InputSyntax::new(';')
    }

    fn complete<'a>(
        completer: &Completer,
        text: &'a str,
        cursor: usize,
        syntax: &'a InputSyntax,
        limit_per_set: usize,
    ) -> CompletionSet {
        completer.complete(CompletionRequest {
            text,
            cursor,
            syntax,
            limit_per_set,
        })
    }

    fn texts(candidates: &[CompletionCandidate]) -> Vec<&str> {
        candidates
            .iter()
            .map(|candidate| candidate.text.as_str())
            .collect()
    }

    #[test]
    fn learns_words_and_lines_as_separate_ranked_sets() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["look", "loot"], &syntax);

        let set = complete(&completer, "loo", 3, &syntax, 8);
        assert_eq!(texts(&set.words), ["loot", "look"]);
        assert_eq!(texts(&set.lines), ["loot", "look"]);
        assert_eq!(set.words[0].range, 0..3);
        assert_eq!(set.lines[0].range, 0..3);
        assert!(set.words[0].score > set.words[1].score);
        assert!(set.lines[0].score > set.lines[1].score);
    }

    #[test]
    fn reset_clears_all_vocabulary_and_learn_history_rebuilds() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("/quit");
        assert_eq!(
            texts(&complete(&completer, "/q", 2, &syntax, 8).words),
            ["/quit"]
        );

        completer.reset();
        assert!(complete(&completer, "/q", 2, &syntax, 8).words.is_empty());

        completer.learn_word("/quit");
        completer.learn_history(["look"], &syntax);
        assert_eq!(
            texts(&complete(&completer, "/q", 2, &syntax, 8).words),
            ["/quit"]
        );
        assert_eq!(
            texts(&complete(&completer, "lo", 2, &syntax, 8).words),
            ["look"]
        );
    }

    #[test]
    fn learn_word_does_not_create_line_candidates() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("local");

        let set = complete(&completer, "loc", 3, &syntax, 8);
        assert_eq!(texts(&set.words), ["local"]);
        assert!(set.lines.is_empty());
    }

    #[test]
    fn learns_input_words_across_compounds_and_seeds_before_history_orders_recency() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("look");
        completer.learn_history(["look", "looks"], &syntax);
        let set = complete(&completer, "loo", 3, &syntax, 8);
        assert_eq!(texts(&set.words), ["looks", "look"]);

        let mut delimiter = Completer::default();
        delimiter.learn_input("n;sh;flee", &syntax);
        let set = complete(&delimiter, "fle", 3, &InputSyntax::new(';'), 8);
        assert_eq!(texts(&set.words), ["flee"]);
    }

    #[test]
    fn duplicates_refresh_recency_and_short_words_are_filtered() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["look", "loot", "look"], &syntax);
        assert_eq!(
            texts(&complete(&completer, "loo", 3, &syntax, 8).words),
            ["look", "loot"]
        );
        completer.learn_word("hi");
        assert!(complete(&completer, "h", 1, &syntax, 8).words.is_empty());
        completer.learn_word("hello");
        assert_eq!(
            texts(&complete(&completer, "h", 1, &syntax, 8).words),
            ["hello"]
        );
    }

    #[test]
    fn case_variants_deduplicate_to_highest_ranked_spelling() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("Helfric");
        completer.learn_word("helfric");
        assert_eq!(
            texts(&complete(&completer, "hel", 3, &syntax, 8).words),
            ["helfric"]
        );

        let mut sequence = Completer::default();
        sequence.learn_history(["play Helfric", "play helfric"], &syntax);
        assert_eq!(
            texts(&complete(&sequence, "play h", 6, &syntax, 8).words),
            ["helfric"]
        );

        let mut trailing = Completer::default();
        trailing.learn_history(["tell helfric", "tell Helfric"], &syntax);
        assert_eq!(
            texts(&complete(&trailing, "tell ", 5, &syntax, 8).words),
            ["Helfric"]
        );
    }

    #[test]
    fn matching_is_case_insensitive_and_preserves_spelling() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("Look");
        completer.learn_word("loot");

        assert_eq!(
            texts(&complete(&completer, "lo", 2, &syntax, 8).words),
            ["loot", "Look"]
        );
        assert_eq!(
            texts(&complete(&completer, "Lo", 2, &syntax, 8).words),
            ["loot", "Look"]
        );
        assert_eq!(
            texts(&complete(&completer, "LO", 2, &syntax, 8).words),
            ["loot", "Look"]
        );
    }

    #[test]
    fn preceding_words_rank_candidates_ahead_of_word_store_fallback() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["k smuggler", "south", "samwise"], &syntax);

        let set = complete(&completer, "k s", 3, &syntax, 8);
        assert_eq!(texts(&set.words), ["smuggler", "samwise", "south"]);
        assert_eq!(set.words[0].range, 2..3);
        assert!(
            set.words
                .windows(2)
                .all(|pair| pair[0].score > pair[1].score)
        );

        completer.learn_history(["open stonedoor", "say south"], &syntax);
        let set = complete(&completer, "open s", 6, &syntax, 8);
        assert_eq!(texts(&set.words).first(), Some(&"stonedoor"));
    }

    #[test]
    fn longer_matched_sequence_outranks_shorter_and_exempts_short_candidates() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["tell samwise do", "tell frodo dart"], &syntax);

        let set = complete(&completer, "tell samwise d", 14, &syntax, 8);
        assert_eq!(texts(&set.words), ["do", "dart"]);

        let set = complete(&completer, "tell frodo d", 12, &syntax, 8);
        assert_eq!(texts(&set.words), ["dart", "do"]);
    }

    #[test]
    fn unseen_word_stops_sequence_walk_at_longest_match() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["tell samwise do"], &syntax);

        let set = complete(&completer, "tell frodo d", 12, &syntax, 8);
        assert_eq!(texts(&set.words), ["do"]);
    }

    #[test]
    fn trailing_space_requires_the_whole_sequence_prefix_to_match() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["play Aelfric"], &syntax);
        let text = "play Aelfric ";
        assert!(
            complete(&completer, text, text.len(), &syntax, 8)
                .words
                .is_empty()
        );

        let mut followed = Completer::default();
        followed.learn_history(["play Aelfric north"], &syntax);
        assert_eq!(
            texts(&complete(&followed, text, text.len(), &syntax, 8).words),
            ["north"]
        );
    }

    #[test]
    fn compound_fragments_reset_preceding_words() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["k oops", "open stonedoor"], &syntax);

        let set = complete(&completer, "k o", 3, &syntax, 8);
        assert_eq!(texts(&set.words), ["oops", "open"]);

        let set = complete(&completer, "k s; o", 6, &syntax, 8);
        assert_eq!(texts(&set.words), ["open", "oops"]);
    }

    #[test]
    fn long_fragment_uses_deepest_retained_sequence_for_short_tail() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["tell samwise do you want to xp"], &syntax);

        let text = "tell samwise do you want to x";
        let set = complete(&completer, text, text.len(), &syntax, 8);
        assert_eq!(texts(&set.words), ["xp"]);
    }

    #[test]
    fn case_insensitive_matching_applies_to_preceding_words_and_candidates() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["k Smuggler", "tell Samwise do"], &syntax);

        let set = complete(&completer, "K s", 3, &syntax, 8);
        assert_eq!(texts(&set.words).first(), Some(&"Smuggler"));

        let set = complete(&completer, "TELL SAMWISE D", 14, &syntax, 8);
        assert_eq!(texts(&set.words), ["do"]);
    }

    #[test]
    fn learn_word_is_word_store_only_and_reset_clears_memory_stats() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("samwise");
        completer.learn_history(["k smuggler"], &syntax);

        let set = complete(&completer, "k s", 3, &syntax, 8);
        assert_eq!(texts(&set.words), ["smuggler", "samwise"]);

        let stats = completer.memory_stats();
        assert!(stats.estimated_bytes > 0);
        assert_eq!(stats.word_entries, 3);
        assert_eq!(stats.line_entries, 1);
        assert_eq!(stats.sequence_nodes, 1);
        assert_eq!(stats.sequence_candidates, 2);
        assert_eq!(stats.max_sequence_words, 4);

        completer.reset();
        let stats = completer.memory_stats();
        assert_eq!(stats.estimated_bytes, 0);
        assert_eq!(stats.word_entries, 0);
        assert_eq!(stats.line_entries, 0);
        assert_eq!(stats.sequence_nodes, 0);
        assert_eq!(stats.sequence_candidates, 0);
    }

    #[test]
    fn max_sequence_words_knob_defaults_to_four_and_zero_disables_sequence_ranking() {
        assert_eq!(CompletionConfig::default().max_sequence_words, 4);

        let mut completer = Completer::new(CompletionConfig {
            max_sequence_words: 0,
            ..CompletionConfig::default()
        });
        let syntax = syntax();
        completer.learn_history(["tell samwise do"], &syntax);

        let text = "tell samwise d";
        let set = complete(&completer, text, text.len(), &syntax, 8);
        assert!(set.words.is_empty());
        let stats = completer.memory_stats();
        assert_eq!(stats.sequence_nodes, 0);
        assert_eq!(stats.sequence_candidates, 0);
        assert_eq!(stats.max_sequence_words, 0);
    }

    #[test]
    fn exact_matches_and_whitespace_queries_are_excluded() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["look"], &syntax);

        let set = complete(&completer, "look", 4, &syntax, 8);
        assert!(set.words.is_empty());
        assert!(set.lines.is_empty());

        let set = complete(&completer, "look ", 5, &syntax, 8);
        assert!(set.words.is_empty());
        assert!(set.lines.is_empty());

        let set = complete(&completer, " ", 1, &syntax, 8);
        assert!(set.words.is_empty());
        assert!(set.lines.is_empty());
    }

    #[test]
    fn word_completion_uses_token_around_cursor_and_respects_delimiter() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["hello", "n;sh;flee"], &syntax);

        let set = complete(&completer, "say he now", 6, &syntax, 8);
        assert_eq!(texts(&set.words), ["hello"]);
        assert_eq!(set.words[0].range, 4..6);

        let set = complete(&completer, "n;sh;fle", 8, &syntax, 8);
        assert_eq!(texts(&set.words), ["flee"]);
        assert_eq!(set.words[0].range, 5..8);
    }

    #[test]
    fn history_words_trim_terminal_punctuation_and_collapse_variants() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["you.", "you!", "your"], &syntax);

        let set = complete(&completer, "you", 3, &syntax, 8);
        assert_eq!(texts(&set.words), ["your"]);

        let set = complete(&completer, "you.", 4, &syntax, 8);
        assert!(set.words.is_empty());

        let set = complete(&completer, "yo", 2, &syntax, 8);
        assert_eq!(texts(&set.words), ["your", "you"]);
    }

    #[test]
    fn learned_words_preserve_sigils_internal_punctuation_and_explicit_spelling() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["don't foo-bar a/b 2.gold #alias /quit"], &syntax);

        assert_eq!(
            texts(&complete(&completer, "don", 3, &syntax, 8).words),
            ["don't"]
        );
        assert_eq!(
            texts(&complete(&completer, "foo-", 4, &syntax, 8).words),
            ["foo-bar"]
        );
        assert_eq!(
            texts(&complete(&completer, "a/", 2, &syntax, 8).words),
            ["a/b"]
        );
        assert_eq!(
            texts(&complete(&completer, "2.", 2, &syntax, 8).words),
            ["2.gold"]
        );
        assert_eq!(
            texts(&complete(&completer, "#a", 2, &syntax, 8).words),
            ["#alias"]
        );
        assert_eq!(
            texts(&complete(&completer, "/q", 2, &syntax, 8).words),
            ["/quit"]
        );

        completer.learn_word("you!");
        assert_eq!(
            texts(&complete(&completer, "you", 3, &syntax, 8).words),
            ["you!"]
        );
    }

    #[test]
    fn line_completion_only_applies_at_end_of_line() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["look north"], &syntax);

        let set = complete(&completer, "lo", 2, &syntax, 8);
        assert_eq!(texts(&set.lines), ["look north"]);

        let set = complete(&completer, "lo now", 2, &syntax, 8);
        assert!(set.lines.is_empty());
    }

    #[test]
    fn limits_apply_independently_and_zero_returns_empty() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["look1", "look2", "look3"], &syntax);

        let set = complete(&completer, "loo", 3, &syntax, 2);
        assert_eq!(set.words.len(), 2);
        assert_eq!(set.lines.len(), 2);

        let set = complete(&completer, "loo", 3, &syntax, 0);
        assert!(set.words.is_empty());
        assert!(set.lines.is_empty());
    }

    #[test]
    fn active_completion_extends_lowercase_common_prefix_and_preserves_spelling() {
        let mut completer = Completer::default();
        completer.learn_word("Loot");
        completer.learn_word("Look");
        completer.learn_word("loot");

        let syntax = syntax();
        let set = complete(&completer, "Lo", 2, &syntax, 8);
        let mut completion = Completion::new(set.words, "Lo").unwrap();
        assert_eq!(completion.common_prefix(), "loo");
        assert_eq!(completion.accept_prefix("loo"), (0..2, "loo".to_owned()));
        assert_eq!(completion.select_next(), (0..3, "loot".to_owned()));
        assert_eq!(completion.cancel(), (0..4, "Lo".to_owned()));

        let set = complete(&completer, "lo", 2, &syntax, 8);
        let completion = Completion::new(set.words, "lo").unwrap();
        assert_eq!(completion.common_prefix(), "loo");
    }

    #[test]
    fn single_candidate_acceptance_preserves_spelling() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("Look");
        let set = complete(&completer, "lo", 2, &syntax, 8);
        let mut completion = Completion::new(set.words, "lo").unwrap();
        assert_eq!(completion.select_next(), (0..2, "Look".to_owned()));
    }

    #[test]
    fn select_previous_starts_from_last_candidate_and_wraps() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["alpha", "alps", "alto"], &syntax);
        let set = complete(&completer, "al", 2, &syntax, 8);
        let mut completion = Completion::new(set.words, "al").unwrap();

        assert_eq!(completion.select_previous().1, "alpha");
        assert_eq!(completion.select_previous().1, "alps");
        assert_eq!(completion.select_previous().1, "alto");
        assert_eq!(completion.select_previous().1, "alpha");
    }

    #[test]
    fn preview_suffix_returns_candidate_remainder_case_insensitively() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("Look");

        let set = complete(&completer, "lo", 2, &syntax, 8);
        let mut completion = Completion::new(set.words, "lo").unwrap();
        assert_eq!(completion.preview_suffix("lo"), Some("ok".to_owned()));
        let _ = completion.select_next();
        assert_eq!(completion.preview_suffix("Look"), None);

        let set = complete(&completer, "Lo", 2, &syntax, 8);
        let completion = Completion::new(set.words, "Lo").unwrap();
        assert_eq!(completion.preview_suffix("Lo"), Some("ok".to_owned()));
    }

    #[test]
    fn preview_suffix_hides_boundary_inside_case_expansion() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("İxy");

        let set = complete(&completer, "i", 1, &syntax, 8);
        assert_eq!(texts(&set.words), ["İxy"]);
        let completion = Completion::new(set.words, "i").unwrap();
        assert_eq!(completion.preview_suffix("i"), None);
    }
}
