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
    /// Full replacement text for that range (the candidate spelling).
    pub text: String,
    /// Higher is better.
    pub score: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompletionScope {
    /// Available in every input fragment.
    Any,
    /// Available only when the current fragment's leading command word matches
    /// one of these values (case-insensitive).
    Commands(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionHint {
    /// Single lexical token used as the replacement for the current token.
    pub text: String,
    pub scope: CompletionScope,
}

#[derive(Clone, Debug)]
pub struct CompletionRequest<'a> {
    pub text: &'a str,
    pub cursor: usize,
    pub syntax: &'a InputSyntax,
    /// Maximum candidates returned.
    pub limit: usize,
    /// Session-scoped hints supplied by client/script logic.
    pub hints: &'a [CompletionHint],
}

#[derive(Clone, Debug, Default)]
pub struct Completer {
    config: CompletionConfig,
    words: LearnedStore,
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
        let mut growth: usize = 0;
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

    pub fn complete(&self, request: CompletionRequest<'_>) -> Vec<CompletionCandidate> {
        if request.cursor > request.text.len() || !request.text.is_char_boundary(request.cursor) {
            return Vec::new();
        }

        if let Some(range) = request.syntax.token_range(request.text, request.cursor) {
            self.word_completions(
                request.text,
                request.cursor,
                &request.text[range.clone()],
                range,
                request.syntax,
                request.limit,
                request.hints,
            )
        } else {
            self.trailing_space_word_completions(
                request.text,
                request.cursor,
                request.syntax,
                request.limit,
                request.hints,
            )
        }
    }

    fn word_completions(
        &self,
        text: &str,
        cursor: usize,
        query: &str,
        range: Range<usize>,
        syntax: &InputSyntax,
        limit: usize,
        hints: &[CompletionHint],
    ) -> Vec<CompletionCandidate> {
        if limit == 0 {
            return Vec::new();
        }
        let folded_query = query.to_lowercase();
        let scope_command = preceding_command_word(syntax, text, cursor, range.start);
        let hint_texts = matching_hint_texts(hints, &folded_query, scope_command);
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

        let mut combined = Vec::with_capacity(limit);
        let mut seen = HashSet::new();
        for hint in hint_texts {
            if combined.len() >= limit {
                break;
            }
            if seen.insert(folded_word(hint).into_owned()) {
                combined.push(hint.to_owned());
            }
        }
        for (text, _) in ordered {
            if combined.len() >= limit {
                break;
            }
            if seen.insert(folded_word(&text).into_owned()) {
                combined.push(text);
            }
        }
        let total = combined.len();
        combined
            .into_iter()
            .enumerate()
            .map(|(index, text)| CompletionCandidate {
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
        hints: &[CompletionHint],
    ) -> Vec<CompletionCandidate> {
        if limit == 0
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
        if words.is_empty() {
            return Vec::new();
        }
        let mut combined = Vec::with_capacity(limit);
        let mut seen = HashSet::new();
        for hint in matching_hint_texts(hints, "", words.first().copied()) {
            if combined.len() >= limit {
                break;
            }
            if seen.insert(folded_word(hint).into_owned()) {
                combined.push(hint.to_owned());
            }
        }
        if self.config.max_sequence_words > 0 && words.len() <= self.config.max_sequence_words {
            let mut node = &self.sequences.root;
            let mut matched = true;
            for word in &words {
                if let Some(child) = node.child(word) {
                    node = child;
                } else {
                    matched = false;
                    break;
                }
            }
            if matched {
                for (_, next) in node.next_words.matching_entries("", None) {
                    if combined.len() >= limit {
                        break;
                    }
                    if seen.insert(folded_word(next).into_owned()) {
                        combined.push(next.to_owned());
                    }
                }
            }
        }
        let total = combined.len();
        combined
            .into_iter()
            .enumerate()
            .map(|(index, text)| CompletionCandidate {
                range: cursor..cursor,
                text,
                score: (total - index) as i64,
            })
            .collect()
    }

    fn memory_stats(&self) -> CompletionMemoryStats {
        let word_entries = self.words.entries();
        let word_text_bytes = self.words.text_bytes();
        let (sequence_nodes, sequence_candidates, sequence_key_bytes) =
            self.sequences.memory_counts();
        let estimated_bytes = word_text_bytes
            .saturating_add(word_entries.saturating_mul(STORE_ENTRY_ESTIMATE))
            .saturating_add(sequence_nodes.saturating_mul(std::mem::size_of::<SequenceNode>()))
            .saturating_add(sequence_candidates.saturating_mul(STORE_ENTRY_ESTIMATE))
            .saturating_add(sequence_key_bytes);
        CompletionMemoryStats {
            estimated_bytes,
            word_entries,
            word_text_bytes,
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

struct AggregatedHint<'a> {
    text: &'a str,
    any_scope: bool,
    commands: Vec<String>,
}

fn matching_hint_texts<'a>(
    hints: &'a [CompletionHint],
    folded_query: &str,
    scope_command: Option<&str>,
) -> Vec<&'a str> {
    let folded_command = scope_command.map(str::to_lowercase);
    let mut aggregated: Vec<AggregatedHint<'a>> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    for hint in hints {
        if hint.text.trim().is_empty() {
            continue;
        }
        let key = folded_word(&hint.text).into_owned();
        let position = match positions.get(&key) {
            Some(position) => *position,
            None => {
                let position = aggregated.len();
                aggregated.push(AggregatedHint {
                    text: &hint.text,
                    any_scope: false,
                    commands: Vec::new(),
                });
                positions.insert(key, position);
                position
            }
        };
        let entry = &mut aggregated[position];
        match &hint.scope {
            CompletionScope::Any => entry.any_scope = true,
            CompletionScope::Commands(commands) => {
                for command in commands {
                    let folded = command.to_lowercase();
                    if !entry.commands.contains(&folded) {
                        entry.commands.push(folded);
                    }
                }
            }
        }
    }
    aggregated
        .into_iter()
        .filter_map(|hint| {
            if !is_strict_prefix_insensitive(folded_query, hint.text) {
                return None;
            }
            let scope_matches = if hint.any_scope {
                true
            } else {
                folded_command
                    .as_ref()
                    .is_some_and(|command| hint.commands.iter().any(|item| item == command))
            };
            scope_matches.then_some(hint.text)
        })
        .collect()
}

fn preceding_command_word<'a>(
    syntax: &InputSyntax,
    text: &'a str,
    cursor: usize,
    before_end: usize,
) -> Option<&'a str> {
    let fragment = syntax.raw_fragment_range(text, cursor)?;
    let before = text.get(fragment.start..before_end)?;
    syntax.words(before).next()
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
        limit: usize,
    ) -> Vec<CompletionCandidate> {
        complete_with_hints(completer, text, cursor, syntax, limit, &[])
    }

    fn complete_with_hints<'a>(
        completer: &Completer,
        text: &'a str,
        cursor: usize,
        syntax: &'a InputSyntax,
        limit: usize,
        hints: &'a [CompletionHint],
    ) -> Vec<CompletionCandidate> {
        completer.complete(CompletionRequest {
            text,
            cursor,
            syntax,
            limit,
            hints,
        })
    }

    fn texts(candidates: &[CompletionCandidate]) -> Vec<&str> {
        candidates
            .iter()
            .map(|candidate| candidate.text.as_str())
            .collect()
    }

    #[test]
    fn learns_words_and_scores_by_recency() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["look", "loot"], &syntax);

        let candidates = complete(&completer, "loo", 3, &syntax, 8);
        assert_eq!(texts(&candidates), ["loot", "look"]);
        assert_eq!(candidates[0].range, 0..3);
        assert!(candidates[0].score > candidates[1].score);
    }

    #[test]
    fn reset_clears_all_vocabulary_and_learn_history_rebuilds() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("/quit");
        assert_eq!(texts(&complete(&completer, "/q", 2, &syntax, 8)), ["/quit"]);

        completer.reset();
        assert!(complete(&completer, "/q", 2, &syntax, 8).is_empty());

        completer.learn_word("/quit");
        completer.learn_history(["look"], &syntax);
        assert_eq!(texts(&complete(&completer, "/q", 2, &syntax, 8)), ["/quit"]);
        assert_eq!(texts(&complete(&completer, "lo", 2, &syntax, 8)), ["look"]);
    }

    #[test]
    fn learns_input_words_across_compounds_and_seeds_before_history_orders_recency() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("look");
        completer.learn_history(["look", "looks"], &syntax);
        let candidates = complete(&completer, "loo", 3, &syntax, 8);
        assert_eq!(texts(&candidates), ["looks", "look"]);

        let mut delimiter = Completer::default();
        delimiter.learn_input("n;sh;flee", &syntax);
        let candidates = complete(&delimiter, "fle", 3, &InputSyntax::new(';'), 8);
        assert_eq!(texts(&candidates), ["flee"]);
    }

    #[test]
    fn duplicates_refresh_recency_and_short_words_are_filtered() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["look", "loot", "look"], &syntax);
        assert_eq!(
            texts(&complete(&completer, "loo", 3, &syntax, 8)),
            ["look", "loot"]
        );
        completer.learn_word("hi");
        assert!(complete(&completer, "h", 1, &syntax, 8).is_empty());
        completer.learn_word("hello");
        assert_eq!(texts(&complete(&completer, "h", 1, &syntax, 8)), ["hello"]);
    }

    #[test]
    fn case_variants_deduplicate_to_highest_ranked_spelling() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("Helfric");
        completer.learn_word("helfric");
        assert_eq!(
            texts(&complete(&completer, "hel", 3, &syntax, 8)),
            ["helfric"]
        );

        let mut sequence = Completer::default();
        sequence.learn_history(["play Helfric", "play helfric"], &syntax);
        assert_eq!(
            texts(&complete(&sequence, "play h", 6, &syntax, 8)),
            ["helfric"]
        );

        let mut trailing = Completer::default();
        trailing.learn_history(["tell helfric", "tell Helfric"], &syntax);
        assert_eq!(
            texts(&complete(&trailing, "tell ", 5, &syntax, 8)),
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
            texts(&complete(&completer, "lo", 2, &syntax, 8)),
            ["loot", "Look"]
        );
        assert_eq!(
            texts(&complete(&completer, "Lo", 2, &syntax, 8)),
            ["loot", "Look"]
        );
        assert_eq!(
            texts(&complete(&completer, "LO", 2, &syntax, 8)),
            ["loot", "Look"]
        );
    }

    #[test]
    fn preceding_words_rank_candidates_ahead_of_word_store_fallback() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["k smuggler", "south", "samwise"], &syntax);

        let candidates = complete(&completer, "k s", 3, &syntax, 8);
        assert_eq!(texts(&candidates), ["smuggler", "samwise", "south"]);
        assert_eq!(candidates[0].range, 2..3);
        assert!(
            candidates
                .windows(2)
                .all(|pair| pair[0].score > pair[1].score)
        );

        completer.learn_history(["open stonedoor", "say south"], &syntax);
        let candidates = complete(&completer, "open s", 6, &syntax, 8);
        assert_eq!(texts(&candidates).first(), Some(&"stonedoor"));
    }

    #[test]
    fn longer_matched_sequence_outranks_shorter_and_exempts_short_candidates() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["tell samwise do", "tell frodo dart"], &syntax);

        let candidates = complete(&completer, "tell samwise d", 14, &syntax, 8);
        assert_eq!(texts(&candidates), ["do", "dart"]);

        let candidates = complete(&completer, "tell frodo d", 12, &syntax, 8);
        assert_eq!(texts(&candidates), ["dart", "do"]);
    }

    #[test]
    fn unseen_word_stops_sequence_walk_at_longest_match() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["tell samwise do"], &syntax);

        let candidates = complete(&completer, "tell frodo d", 12, &syntax, 8);
        assert_eq!(texts(&candidates), ["do"]);
    }

    #[test]
    fn trailing_space_requires_the_whole_sequence_prefix_to_match() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["play Aelfric"], &syntax);
        let text = "play Aelfric ";
        assert!(complete(&completer, text, text.len(), &syntax, 8).is_empty());

        let mut followed = Completer::default();
        followed.learn_history(["play Aelfric north"], &syntax);
        assert_eq!(
            texts(&complete(&followed, text, text.len(), &syntax, 8)),
            ["north"]
        );
    }

    #[test]
    fn compound_fragments_reset_preceding_words() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["k oops", "open stonedoor"], &syntax);

        let candidates = complete(&completer, "k o", 3, &syntax, 8);
        assert_eq!(texts(&candidates), ["oops", "open"]);

        let candidates = complete(&completer, "k s; o", 6, &syntax, 8);
        assert_eq!(texts(&candidates), ["open", "oops"]);
    }

    #[test]
    fn long_fragment_uses_deepest_retained_sequence_for_short_tail() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["tell samwise do you want to xp"], &syntax);

        let text = "tell samwise do you want to x";
        let candidates = complete(&completer, text, text.len(), &syntax, 8);
        assert_eq!(texts(&candidates), ["xp"]);
    }

    #[test]
    fn case_insensitive_matching_applies_to_preceding_words_and_candidates() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["k Smuggler", "tell Samwise do"], &syntax);

        let candidates = complete(&completer, "K s", 3, &syntax, 8);
        assert_eq!(texts(&candidates).first(), Some(&"Smuggler"));

        let candidates = complete(&completer, "TELL SAMWISE D", 14, &syntax, 8);
        assert_eq!(texts(&candidates), ["do"]);
    }

    #[test]
    fn learn_word_is_word_store_only_and_reset_clears_memory_stats() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("samwise");
        completer.learn_history(["k smuggler"], &syntax);

        let candidates = complete(&completer, "k s", 3, &syntax, 8);
        assert_eq!(texts(&candidates), ["smuggler", "samwise"]);

        let stats = completer.memory_stats();
        assert!(stats.estimated_bytes > 0);
        assert_eq!(stats.word_entries, 3);
        assert_eq!(stats.sequence_nodes, 1);
        assert_eq!(stats.sequence_candidates, 2);
        assert_eq!(stats.max_sequence_words, 4);

        completer.reset();
        let stats = completer.memory_stats();
        assert_eq!(stats.estimated_bytes, 0);
        assert_eq!(stats.word_entries, 0);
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
        let candidates = complete(&completer, text, text.len(), &syntax, 8);
        assert!(candidates.is_empty());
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

        assert!(complete(&completer, "look", 4, &syntax, 8).is_empty());
        assert!(complete(&completer, "look ", 5, &syntax, 8).is_empty());
        assert!(complete(&completer, " ", 1, &syntax, 8).is_empty());
    }

    #[test]
    fn word_completion_uses_token_around_cursor_and_respects_delimiter() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["hello", "n;sh;flee"], &syntax);

        let candidates = complete(&completer, "say he now", 6, &syntax, 8);
        assert_eq!(texts(&candidates), ["hello"]);
        assert_eq!(candidates[0].range, 4..6);

        let candidates = complete(&completer, "n;sh;fle", 8, &syntax, 8);
        assert_eq!(texts(&candidates), ["flee"]);
        assert_eq!(candidates[0].range, 5..8);
    }

    #[test]
    fn history_words_trim_terminal_punctuation_and_collapse_variants() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["you.", "you!", "your"], &syntax);

        let candidates = complete(&completer, "you", 3, &syntax, 8);
        assert_eq!(texts(&candidates), ["your"]);

        assert!(complete(&completer, "you.", 4, &syntax, 8).is_empty());

        let candidates = complete(&completer, "yo", 2, &syntax, 8);
        assert_eq!(texts(&candidates), ["your", "you"]);
    }

    #[test]
    fn learned_words_preserve_sigils_internal_punctuation_and_explicit_spelling() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["don't foo-bar a/b 2.gold #alias /quit"], &syntax);

        assert_eq!(
            texts(&complete(&completer, "don", 3, &syntax, 8)),
            ["don't"]
        );
        assert_eq!(
            texts(&complete(&completer, "foo-", 4, &syntax, 8)),
            ["foo-bar"]
        );
        assert_eq!(texts(&complete(&completer, "a/", 2, &syntax, 8)), ["a/b"]);
        assert_eq!(
            texts(&complete(&completer, "2.", 2, &syntax, 8)),
            ["2.gold"]
        );
        assert_eq!(
            texts(&complete(&completer, "#a", 2, &syntax, 8)),
            ["#alias"]
        );
        assert_eq!(texts(&complete(&completer, "/q", 2, &syntax, 8)), ["/quit"]);

        completer.learn_word("you!");
        assert_eq!(texts(&complete(&completer, "you", 3, &syntax, 8)), ["you!"]);
    }

    #[test]
    fn limit_applies_and_zero_returns_empty() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["look1", "look2", "look3"], &syntax);

        assert_eq!(complete(&completer, "loo", 3, &syntax, 2).len(), 2);
        assert!(complete(&completer, "loo", 3, &syntax, 0).is_empty());
    }

    #[test]
    fn active_completion_extends_lowercase_common_prefix_and_preserves_spelling() {
        let mut completer = Completer::default();
        completer.learn_word("Loot");
        completer.learn_word("Look");
        completer.learn_word("loot");

        let syntax = syntax();
        let candidates = complete(&completer, "Lo", 2, &syntax, 8);
        let mut completion = Completion::new(candidates, "Lo").unwrap();
        assert_eq!(completion.common_prefix(), "loo");
        assert_eq!(completion.accept_prefix("loo"), (0..2, "loo".to_owned()));
        assert_eq!(completion.select_next(), (0..3, "loot".to_owned()));
        assert_eq!(completion.cancel(), (0..4, "Lo".to_owned()));

        let candidates = complete(&completer, "lo", 2, &syntax, 8);
        let completion = Completion::new(candidates, "lo").unwrap();
        assert_eq!(completion.common_prefix(), "loo");
    }

    #[test]
    fn single_candidate_acceptance_preserves_spelling() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("Look");
        let candidates = complete(&completer, "lo", 2, &syntax, 8);
        let mut completion = Completion::new(candidates, "lo").unwrap();
        assert_eq!(completion.select_next(), (0..2, "Look".to_owned()));
    }

    #[test]
    fn select_previous_starts_from_last_candidate_and_wraps() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["alpha", "alps", "alto"], &syntax);
        let candidates = complete(&completer, "al", 2, &syntax, 8);
        let mut completion = Completion::new(candidates, "al").unwrap();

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

        let candidates = complete(&completer, "lo", 2, &syntax, 8);
        let mut completion = Completion::new(candidates, "lo").unwrap();
        assert_eq!(completion.preview_suffix("lo"), Some("ok".to_owned()));
        let _ = completion.select_next();
        assert_eq!(completion.preview_suffix("Look"), None);

        let candidates = complete(&completer, "Lo", 2, &syntax, 8);
        let completion = Completion::new(candidates, "Lo").unwrap();
        assert_eq!(completion.preview_suffix("Lo"), Some("ok".to_owned()));
    }

    #[test]
    fn preview_suffix_hides_boundary_inside_case_expansion() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("İxy");

        let candidates = complete(&completer, "i", 1, &syntax, 8);
        assert_eq!(texts(&candidates), ["İxy"]);
        let completion = Completion::new(candidates, "i").unwrap();
        assert_eq!(completion.preview_suffix("i"), None);
    }

    #[test]
    fn hints_filter_by_scope_prefix_and_compound_fragment() {
        let completer = Completer::default();
        let syntax = syntax();
        let hints = [
            CompletionHint {
                text: "hiddensla".to_owned(),
                scope: CompletionScope::Commands(vec!["open".to_owned(), "close".to_owned()]),
            },
            CompletionHint {
                text: "Ithilien".to_owned(),
                scope: CompletionScope::Any,
            },
        ];

        let candidates = complete_with_hints(&completer, "open h", 6, &syntax, 8, &hints);
        assert_eq!(texts(&candidates), ["hiddensla"]);
        assert_eq!(candidates[0].range, 5..6);

        assert!(complete_with_hints(&completer, "look h", 6, &syntax, 8, &hints).is_empty());
        assert_eq!(
            texts(&complete_with_hints(
                &completer, "look I", 6, &syntax, 8, &hints
            )),
            ["Ithilien"]
        );

        let text = "look h; open h";
        assert_eq!(
            texts(&complete_with_hints(
                &completer,
                text,
                text.len(),
                &syntax,
                8,
                &hints
            )),
            ["hiddensla"]
        );

        assert!(complete_with_hints(&completer, "op", 2, &syntax, 8, &hints).is_empty());
    }

    #[test]
    fn hint_command_aliases_match_exact_case_insensitive_command_word() {
        let completer = Completer::default();
        let syntax = syntax();
        let hints = [CompletionHint {
            text: "stonedoor".to_owned(),
            scope: CompletionScope::Commands(
                ["o", "op", "ope", "open"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            ),
        }];

        for command in ["o", "op", "ope", "open", "OPEN"] {
            let text = format!("{command} st");
            let candidates = complete_with_hints(&completer, &text, text.len(), &syntax, 8, &hints);
            assert_eq!(texts(&candidates), ["stonedoor"], "command {command}");
            assert_eq!(candidates[0].range, command.len() + 1..text.len());
        }

        let text = "openx st";
        assert!(complete_with_hints(&completer, text, text.len(), &syntax, 8, &hints).is_empty());
        assert!(complete_with_hints(&completer, "st", 2, &syntax, 8, &hints).is_empty());
    }

    #[test]
    fn hints_participate_in_trailing_space_completion_even_without_sequences() {
        let completer = Completer::new(CompletionConfig {
            max_sequence_words: 0,
            ..CompletionConfig::default()
        });
        let syntax = syntax();
        let hints = [CompletionHint {
            text: "hiddensla".to_owned(),
            scope: CompletionScope::Commands(vec!["open".to_owned()]),
        }];

        assert_eq!(
            texts(&complete_with_hints(
                &completer, "open ", 5, &syntax, 8, &hints
            )),
            ["hiddensla"]
        );
        assert!(complete_with_hints(&completer, "look ", 5, &syntax, 8, &hints).is_empty());
        assert!(complete_with_hints(&completer, " ", 1, &syntax, 8, &hints).is_empty());

        let short = [CompletionHint {
            text: "ab".to_owned(),
            scope: CompletionScope::Any,
        }];
        assert_eq!(
            texts(&complete_with_hints(&completer, "a", 1, &syntax, 8, &short)),
            ["ab"]
        );
    }

    #[test]
    fn hints_rank_ahead_dedupe_with_learned_and_combine_scopes() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["loot", "look"], &syntax);

        let hints = [
            CompletionHint {
                text: "Loot".to_owned(),
                scope: CompletionScope::Any,
            },
            CompletionHint {
                text: "loot".to_owned(),
                scope: CompletionScope::Commands(vec!["open".to_owned()]),
            },
            CompletionHint {
                text: "loot".to_owned(),
                scope: CompletionScope::Commands(vec!["close".to_owned()]),
            },
        ];
        let candidates = complete_with_hints(&completer, "lo", 2, &syntax, 8, &hints);
        assert_eq!(texts(&candidates), ["Loot", "look"]);
        assert!(
            candidates
                .windows(2)
                .all(|pair| pair[0].score > pair[1].score)
        );

        let scoped = [
            CompletionHint {
                text: "StoneDoor".to_owned(),
                scope: CompletionScope::Commands(vec!["open".to_owned()]),
            },
            CompletionHint {
                text: "stonedoor".to_owned(),
                scope: CompletionScope::Commands(vec!["close".to_owned()]),
            },
        ];
        for command in ["open", "close"] {
            let text = format!("{command} st");
            assert_eq!(
                texts(&complete_with_hints(
                    &completer,
                    &text,
                    text.len(),
                    &syntax,
                    8,
                    &scoped
                )),
                ["StoneDoor"]
            );
        }
        assert!(complete_with_hints(&completer, "look st", 7, &syntax, 8, &scoped).is_empty());

        let union = [
            CompletionHint {
                text: "Door".to_owned(),
                scope: CompletionScope::Commands(vec!["open".to_owned()]),
            },
            CompletionHint {
                text: "door".to_owned(),
                scope: CompletionScope::Any,
            },
        ];
        assert_eq!(
            texts(&complete_with_hints(
                &completer, "look do", 7, &syntax, 8, &union
            )),
            ["Door"]
        );
    }

    #[test]
    fn hints_rank_before_learned_trailing_completions_and_respect_limit() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_history(["open stonedoor"], &syntax);
        let hints = [
            CompletionHint {
                text: "stoneway".to_owned(),
                scope: CompletionScope::Commands(vec!["open".to_owned()]),
            },
            CompletionHint {
                text: "StoneDoor".to_owned(),
                scope: CompletionScope::Commands(vec!["open".to_owned()]),
            },
        ];

        assert_eq!(
            texts(&complete_with_hints(
                &completer, "open ", 5, &syntax, 8, &hints
            )),
            ["stoneway", "StoneDoor"]
        );
        assert_eq!(
            texts(&complete_with_hints(
                &completer, "open st", 7, &syntax, 8, &hints
            )),
            ["stoneway", "StoneDoor"]
        );

        let mut limit_completer = Completer::default();
        limit_completer.learn_word("look");
        let limited = [
            CompletionHint {
                text: "Loot".to_owned(),
                scope: CompletionScope::Any,
            },
            CompletionHint {
                text: "loft".to_owned(),
                scope: CompletionScope::Any,
            },
        ];
        let candidates = complete_with_hints(&limit_completer, "lo", 2, &syntax, 2, &limited);
        assert_eq!(texts(&candidates), ["Loot", "loft"]);
        assert_eq!(
            candidates
                .iter()
                .map(|candidate| candidate.score)
                .collect::<Vec<_>>(),
            [2, 1]
        );
    }
}
