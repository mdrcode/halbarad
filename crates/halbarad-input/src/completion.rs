use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;

use crate::InputSyntax;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaseMode {
    #[default]
    Smart,
    Insensitive,
    Sensitive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompletionConfig {
    pub case_mode: CaseMode,
    pub min_word_graphemes: usize,
}

impl Default for CompletionConfig {
    fn default() -> Self {
        Self {
            case_mode: CaseMode::Smart,
            min_word_graphemes: 3,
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
    next_score: i64,
}

impl Completer {
    pub fn new(config: CompletionConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    pub fn reset(&mut self) {
        self.words = LearnedStore::default();
        self.lines = LearnedStore::default();
        self.next_score = 0;
    }

    pub fn learn_input(&mut self, input_line: &str, syntax: &InputSyntax) {
        if input_line.trim().is_empty() {
            return;
        }
        let score = self.bump_score();
        self.lines.learn(input_line, score);
        for word in syntax.words(input_line) {
            let score = self.bump_score();
            self.words.learn(word, score);
        }
    }

    pub fn learn_word(&mut self, word: &str) {
        if word.trim().is_empty() {
            return;
        }
        let score = self.bump_score();
        self.words.learn(word, score);
    }

    pub fn learn_history<I, S>(&mut self, lines: I, syntax: &InputSyntax)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for line in lines {
            self.learn_input(line.as_ref(), syntax);
        }
    }

    pub fn complete(&self, request: CompletionRequest<'_>) -> CompletionSet {
        let mut set = CompletionSet::default();
        if request.cursor > request.text.len() || !request.text.is_char_boundary(request.cursor) {
            return set;
        }

        if let Some(range) = request.syntax.token_range(request.text, request.cursor) {
            let query = &request.text[range.clone()];
            let case_sensitive = self.case_sensitive_for(query);
            set.words = self.words.matches(
                query,
                case_sensitive,
                Some(self.config.min_word_graphemes),
                range,
                request.limit_per_set,
            );
        }

        if request.cursor == request.text.len() && !request.text.trim().is_empty() {
            let case_sensitive = self.case_sensitive_for(request.text);
            set.lines = self.lines.matches(
                request.text,
                case_sensitive,
                None,
                0..request.text.len(),
                request.limit_per_set,
            );
        }

        set
    }

    pub(crate) fn case_sensitive_for(&self, query: &str) -> bool {
        match self.config.case_mode {
            CaseMode::Smart => query.chars().any(char::is_uppercase),
            CaseMode::Insensitive => false,
            CaseMode::Sensitive => true,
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
    fn learn(&mut self, text: &str, score: i64) {
        if let Some((key, old_score)) = self.by_text.get_key_value(text) {
            let key = Arc::clone(key);
            let old_score = *old_score;
            self.by_text.insert(Arc::clone(&key), score);
            self.by_score.remove(&old_score);
            self.by_score.insert(score, key);
            return;
        }
        let key: Arc<str> = Arc::from(text);
        self.by_text.insert(Arc::clone(&key), score);
        self.by_score.insert(score, key);
    }

    fn matches(
        &self,
        query: &str,
        case_sensitive: bool,
        min_graphemes: Option<usize>,
        range: Range<usize>,
        limit: usize,
    ) -> Vec<CompletionCandidate> {
        if limit == 0 {
            return Vec::new();
        }
        let folded_query = (!case_sensitive).then(|| query.to_lowercase());
        self.by_score
            .iter()
            .rev()
            .filter(|(_, text)| {
                min_graphemes.is_none_or(|minimum| text.graphemes(true).count() >= minimum)
                    && is_strict_prefix(query, folded_query.as_deref(), text, case_sensitive)
            })
            .take(limit)
            .map(|(score, text)| CompletionCandidate {
                range: range.clone(),
                text: text.to_string(),
                score: *score,
            })
            .collect()
    }
}

fn is_strict_prefix(
    query: &str,
    folded_query: Option<&str>,
    candidate: &str,
    case_sensitive: bool,
) -> bool {
    if case_sensitive {
        candidate.starts_with(query) && candidate.len() > query.len()
    } else {
        let folded_candidate = candidate.to_lowercase();
        let query = folded_query.unwrap_or(query);
        folded_candidate.starts_with(query) && folded_candidate.len() > query.len()
    }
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

fn common_prefix(candidates: &[CompletionCandidate], case_sensitive: bool) -> String {
    let Some(first) = candidates.first() else {
        return String::new();
    };
    if case_sensitive {
        let mut prefix = String::new();
        for (index, ch) in first.text.char_indices() {
            let end = index + ch.len_utf8();
            let candidate_prefix = &first.text[..end];
            if candidates
                .iter()
                .all(|candidate| candidate.text.starts_with(candidate_prefix))
            {
                prefix = candidate_prefix.to_owned();
            } else {
                break;
            }
        }
        prefix
    } else {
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
}

/// Active completion candidates and the composer range they replace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    candidates: Vec<CompletionCandidate>,
    selected: usize,
    range: Range<usize>,
    original: String,
    started: bool,
    case_sensitive: bool,
    show_ghost_preview: bool,
    show_carousel_preview: bool,
}

impl Completion {
    pub(crate) fn new(
        candidates: Vec<CompletionCandidate>,
        source_text: &str,
        case_sensitive: bool,
    ) -> Option<Self> {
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
            case_sensitive,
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
        common_prefix(&self.candidates, self.case_sensitive)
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
        let suffix = if self.case_sensitive {
            candidate.strip_prefix(current)?
        } else {
            strip_prefix_case_insensitive(candidate, current)?
        };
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
    fn smart_case_matches_lowercase_insensitively_and_uppercase_sensitively() {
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
            ["Look"]
        );
        assert!(complete(&completer, "LO", 2, &syntax, 8).words.is_empty());

        let mut insensitive = Completer::new(CompletionConfig {
            case_mode: CaseMode::Insensitive,
            ..CompletionConfig::default()
        });
        insensitive.learn_word("Look");
        insensitive.learn_word("loot");
        assert_eq!(
            texts(&complete(&insensitive, "LO", 2, &syntax, 8).words),
            ["loot", "Look"]
        );

        let mut sensitive = Completer::new(CompletionConfig {
            case_mode: CaseMode::Sensitive,
            ..CompletionConfig::default()
        });
        sensitive.learn_word("Look");
        sensitive.learn_word("loot");
        assert_eq!(
            texts(&complete(&sensitive, "lo", 2, &syntax, 8).words),
            ["loot"]
        );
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
    fn active_completion_extends_common_prefix_with_smart_case() {
        let mut completer = Completer::default();
        completer.learn_word("Loot");
        completer.learn_word("Look");
        completer.learn_word("loot");

        let syntax = syntax();
        let set = complete(&completer, "Lo", 2, &syntax, 8);
        let case_sensitive = completer.case_sensitive_for("Lo");
        let mut completion = Completion::new(set.words, "Lo", case_sensitive).unwrap();
        assert_eq!(completion.common_prefix(), "Loo");
        assert_eq!(completion.accept_prefix("Loo"), (0..2, "Loo".to_owned()));
        assert_eq!(completion.select_next(), (0..3, "Look".to_owned()));
        assert_eq!(completion.cancel(), (0..4, "Lo".to_owned()));

        let set = complete(&completer, "lo", 2, &syntax, 8);
        let case_sensitive = completer.case_sensitive_for("lo");
        let completion = Completion::new(set.words, "lo", case_sensitive).unwrap();
        assert_eq!(completion.common_prefix(), "loo");
    }

    #[test]
    fn single_candidate_acceptance_preserves_spelling() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("Look");
        let set = complete(&completer, "lo", 2, &syntax, 8);
        let mut completion =
            Completion::new(set.words, "lo", completer.case_sensitive_for("lo")).unwrap();
        assert_eq!(completion.select_next(), (0..2, "Look".to_owned()));
    }

    #[test]
    fn preview_suffix_returns_candidate_remainder_under_case_mode() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("Look");

        let set = complete(&completer, "lo", 2, &syntax, 8);
        let mut completion =
            Completion::new(set.words, "lo", completer.case_sensitive_for("lo")).unwrap();
        assert_eq!(completion.preview_suffix("lo"), Some("ok".to_owned()));
        let _ = completion.select_next();
        assert_eq!(completion.preview_suffix("Look"), None);

        let set = complete(&completer, "Lo", 2, &syntax, 8);
        let completion =
            Completion::new(set.words, "Lo", completer.case_sensitive_for("Lo")).unwrap();
        assert_eq!(completion.preview_suffix("Lo"), Some("ok".to_owned()));
    }

    #[test]
    fn preview_suffix_hides_boundary_inside_case_expansion() {
        let mut completer = Completer::default();
        let syntax = syntax();
        completer.learn_word("İxy");

        let set = complete(&completer, "i", 1, &syntax, 8);
        assert_eq!(texts(&set.words), ["İxy"]);
        let completion =
            Completion::new(set.words, "i", completer.case_sensitive_for("i")).unwrap();
        assert_eq!(completion.preview_suffix("i"), None);
    }
}
