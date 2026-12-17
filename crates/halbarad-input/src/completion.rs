use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

const MAX_CANDIDATES: usize = 8;

/// Active completion candidates and the composer range they replace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    candidates: Vec<String>,
    selected: usize,
    range: Range<usize>,
    original: String,
    started: bool,
}

impl Completion {
    /// Build candidates for the token under the cursor.
    ///
    /// Tokens are bounded by whitespace and the configured compound delimiter.
    /// Local commands and history words are available from the first typed
    /// character, but candidate words shorter than three graphemes are ignored
    /// so single-letter prefixes do not flood the list with tiny words. Matching
    /// is case-insensitive, but candidate spelling is preserved. The current
    /// token is excluded, duplicates are dropped, and the result is capped.
    pub fn from_sources<'a>(
        text: &str,
        cursor: usize,
        delimiter: char,
        commands: impl IntoIterator<Item = &'a str>,
        history: impl IntoIterator<Item = &'a str>,
    ) -> Option<Self> {
        let (start, end) = token_range(text, cursor, delimiter)?;
        let token = &text[start..end];
        if token.is_empty() {
            return None;
        }

        let mut candidates = Vec::new();
        collect_candidates(commands, token, 3, delimiter, &mut candidates);
        collect_candidates(history, token, 3, delimiter, &mut candidates);

        (!candidates.is_empty()).then_some(Self {
            candidates,
            selected: 0,
            range: start..end,
            original: token.to_owned(),
            started: false,
        })
    }

    pub fn token(text: &str, cursor: usize, delimiter: char) -> Option<&str> {
        let (start, end) = token_range(text, cursor, delimiter)?;
        Some(&text[start..end])
    }

    pub fn token_graphemes(text: &str, cursor: usize, delimiter: char) -> Option<usize> {
        Self::token(text, cursor, delimiter).map(|token| token.graphemes(true).count())
    }

    pub fn candidates(&self) -> &[String] {
        &self.candidates
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn original(&self) -> &str {
        &self.original
    }

    pub fn common_prefix(&self) -> String {
        let Some(first) = self.candidates.first() else {
            return String::new();
        };
        let mut prefix = String::new();
        for (index, ch) in first.char_indices() {
            let end = index + ch.len_utf8();
            let candidate_prefix = &first[..end];
            let lower = candidate_prefix.to_lowercase();
            if self
                .candidates
                .iter()
                .all(|candidate| candidate.to_lowercase().starts_with(&lower))
            {
                prefix = candidate_prefix.to_owned();
            } else {
                break;
            }
        }
        prefix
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
    ///
    /// The returned range covers the text currently in the composer. The
    /// internal range then follows the selected candidate so the next cycle
    /// replaces the previous completion rather than leaving its suffix behind.
    pub fn select_next(&mut self) -> (Range<usize>, String) {
        if self.started {
            self.selected = (self.selected + 1) % self.candidates.len();
        } else {
            self.started = true;
        }

        let replace = self.range.clone();
        let candidate = self.candidates[self.selected].clone();
        self.range.end = self.range.start + candidate.len();
        (replace, candidate)
    }
}

fn is_word_boundary(ch: char, delimiter: char) -> bool {
    ch.is_whitespace() || ch == delimiter
}

fn collect_candidates<'a>(
    sources: impl IntoIterator<Item = &'a str>,
    token: &str,
    min_word_graphemes: usize,
    delimiter: char,
    candidates: &mut Vec<String>,
) {
    let token_lower = token.to_lowercase();
    for source in sources {
        for word in source
            .split(|ch: char| is_word_boundary(ch, delimiter))
            .filter(|word| !word.is_empty())
        {
            let word_lower = word.to_lowercase();
            if word.graphemes(true).count() < min_word_graphemes
                || word_lower == token_lower
                || !word_lower.starts_with(&token_lower)
                || candidates
                    .iter()
                    .any(|candidate| candidate.to_lowercase() == word_lower)
            {
                continue;
            }
            candidates.push(word.to_owned());
            if candidates.len() == MAX_CANDIDATES {
                return;
            }
        }
    }
}

fn token_range(text: &str, cursor: usize, delimiter: char) -> Option<(usize, usize)> {
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }

    let start = text[..cursor]
        .rfind(|ch: char| is_word_boundary(ch, delimiter))
        .map(|index| index + text[index..].chars().next().map_or(0, char::len_utf8))
        .unwrap_or(0);
    let end = text[cursor..]
        .find(|ch: char| is_word_boundary(ch, delimiter))
        .map(|index| cursor + index)
        .unwrap_or(text.len());

    (start < end).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_token_prefix_from_sources() {
        let commands = ["/password", "/prompt-echo", "/quit"];
        let history = ["look"];
        let completion = Completion::from_sources("/p", 2, ';', commands, history).unwrap();
        assert_eq!(completion.candidates(), ["/password", "/prompt-echo"]);
        assert_eq!(completion.selected(), 0);
    }

    #[test]
    fn deduplicates_and_ignores_exact_tokens() {
        let completion =
            Completion::from_sources("lo", 2, ';', [], ["look", "loot", "look"]).unwrap();
        assert_eq!(completion.candidates(), ["look", "loot"]);
        assert!(Completion::from_sources("look", 4, ';', [], ["look"]).is_none());
        assert!(Completion::from_sources("look ", 5, ';', [], ["look"]).is_none());
    }

    #[test]
    fn extends_common_prefix_and_cancels_to_original() {
        let mut completion = Completion::from_sources("he", 2, ';', [], ["hello", "help"]).unwrap();
        assert_eq!(completion.common_prefix(), "hel");
        assert_eq!(completion.original(), "he");
        assert_eq!(completion.accept_prefix("hel"), (0..2, "hel".to_owned()));
        assert_eq!(completion.select_next(), (0..3, "hello".to_owned()));
        assert_eq!(completion.cancel(), (0..5, "he".to_owned()));
    }

    #[test]
    fn cycles_and_tracks_replaced_range() {
        let mut completion = Completion::from_sources("he", 2, ';', [], ["hello", "help"]).unwrap();
        assert_eq!(completion.select_next(), (0..2, "hello".to_owned()));
        assert_eq!(completion.select_next(), (0..5, "help".to_owned()));
        assert_eq!(completion.select_next(), (0..4, "hello".to_owned()));
    }

    #[test]
    fn completes_the_word_around_the_cursor() {
        let completion = Completion::from_sources("say he now", 6, ';', [], ["hello"]).unwrap();
        let (range, candidate) = {
            let mut completion = completion;
            completion.select_next()
        };
        assert_eq!(range, 4..6);
        assert_eq!(candidate, "hello");
    }

    #[test]
    fn matches_case_insensitively_and_preserves_spelling() {
        let mut completion =
            Completion::from_sources("LOO", 3, ';', [], ["Look", "look", "loot"]).unwrap();
        assert_eq!(completion.candidates(), ["Look", "loot"]);
        assert_eq!(completion.select_next(), (0..3, "Look".to_owned()));
        assert!(Completion::from_sources("Look", 4, ';', [], ["look"]).is_none());
        assert_eq!(
            Completion::from_sources("l", 1, ';', [], ["Look", "Loot"])
                .unwrap()
                .common_prefix(),
            "Loo"
        );
    }

    #[test]
    fn single_character_prefix_completes_long_words() {
        assert!(Completion::from_sources("/", 1, ';', ["/quit"], []).is_some());
        assert!(Completion::from_sources("l", 1, ';', [], ["look"]).is_some());
        assert!(Completion::from_sources("h", 1, ';', [], ["hi"]).is_none());
    }

    #[test]
    fn rejects_cursor_outside_text_and_whitespace() {
        assert!(Completion::from_sources("abc", 4, ';', [], ["abcd"]).is_none());
        assert!(Completion::from_sources("abc ", 4, ';', [], ["abcd"]).is_none());
        assert!(Completion::from_sources("a", 1, ';', [], ["abcd"]).is_some());
        assert!(Completion::from_sources("ab", 2, ';', [], ["abcd"]).is_some());
    }

    #[test]
    fn token_and_candidates_respect_compound_delimiter() {
        assert_eq!(Completion::token("n;sh;fle", 8, ';'), Some("fle"));
        assert_eq!(Completion::token("n;sh;flee;", 10, ';'), None);
        assert_eq!(Completion::token("n;sh;flee", 4, ';'), Some("sh"));
        assert_eq!(Completion::token("n;sh;flee", 5, ';'), Some("flee"));

        let mut completion =
            Completion::from_sources("n;sh;fle", 8, ';', [], ["n;sh;flee"]).unwrap();
        assert_eq!(completion.candidates(), ["flee"]);
        assert_eq!(completion.original(), "fle");
        assert_eq!(completion.select_next(), (5..8, "flee".to_owned()));
    }

    #[test]
    fn commands_after_compound_delimiter_match_the_last_fragment() {
        let mut completion = Completion::from_sources("n;/con", 6, ';', ["/config"], []).unwrap();
        assert_eq!(completion.candidates(), ["/config"]);
        assert_eq!(completion.select_next(), (2..6, "/config".to_owned()));
    }

    #[test]
    fn splits_history_words_on_the_compound_delimiter() {
        let completion = Completion::from_sources("fle", 3, ';', [], ["n;sh;flee"]).unwrap();
        assert_eq!(completion.candidates(), ["flee"]);
    }

    #[test]
    fn supports_custom_and_multibyte_delimiters() {
        assert_eq!(Completion::token("n|sh|fle", 8, '|'), Some("fle"));
        assert_eq!(Completion::token("n»sh»fle", 10, '»'), Some("fle"));
    }
}
