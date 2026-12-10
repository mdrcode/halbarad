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
    /// Build candidates for the whitespace-delimited token under the cursor.
    ///
    /// Local commands and history words are available from the first typed
    /// character, but candidate words shorter than three graphemes are ignored
    /// so single-letter prefixes do not flood the list with tiny words. The
    /// current token is excluded, duplicates are dropped, and the result is
    /// capped.
    pub fn from_sources<'a>(
        text: &str,
        cursor: usize,
        commands: impl IntoIterator<Item = &'a str>,
        history: impl IntoIterator<Item = &'a str>,
    ) -> Option<Self> {
        let (start, end) = token_range(text, cursor)?;
        let token = &text[start..end];
        if token.is_empty() {
            return None;
        }

        let mut candidates = Vec::new();
        collect_candidates(commands, token, 3, &mut candidates);
        collect_candidates(history, token, 3, &mut candidates);

        (!candidates.is_empty()).then_some(Self {
            candidates,
            selected: 0,
            range: start..end,
            original: token.to_owned(),
            started: false,
        })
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
        let mut candidates = self.candidates.iter();
        let Some(first) = candidates.next() else {
            return String::new();
        };
        let mut prefix = String::new();
        for (index, ch) in first.chars().enumerate() {
            if self
                .candidates
                .iter()
                .all(|candidate| candidate.chars().nth(index) == Some(ch))
            {
                prefix.push(ch);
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

fn collect_candidates<'a>(
    sources: impl IntoIterator<Item = &'a str>,
    token: &str,
    min_word_graphemes: usize,
    candidates: &mut Vec<String>,
) {
    for source in sources {
        for word in source.split_whitespace() {
            if word.graphemes(true).count() < min_word_graphemes
                || word == token
                || !word.starts_with(token)
                || candidates.iter().any(|candidate| candidate == word)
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

fn token_range(text: &str, cursor: usize) -> Option<(usize, usize)> {
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }

    let start = text[..cursor]
        .rfind(char::is_whitespace)
        .map(|index| index + 1)
        .unwrap_or(0);
    let end = text[cursor..]
        .find(char::is_whitespace)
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
        let completion = Completion::from_sources("/p", 2, commands, history).unwrap();
        assert_eq!(completion.candidates(), ["/password", "/prompt-echo"]);
        assert_eq!(completion.selected(), 0);
    }

    #[test]
    fn deduplicates_and_ignores_exact_tokens() {
        let completion = Completion::from_sources("lo", 2, [], ["look", "loot", "look"]).unwrap();
        assert_eq!(completion.candidates(), ["look", "loot"]);
        assert!(Completion::from_sources("look", 4, [], ["look"]).is_none());
        assert!(Completion::from_sources("look ", 5, [], ["look"]).is_none());
    }

    #[test]
    fn extends_common_prefix_and_cancels_to_original() {
        let mut completion = Completion::from_sources("he", 2, [], ["hello", "help"]).unwrap();
        assert_eq!(completion.common_prefix(), "hel");
        assert_eq!(completion.original(), "he");
        assert_eq!(completion.accept_prefix("hel"), (0..2, "hel".to_owned()));
        assert_eq!(completion.select_next(), (0..3, "hello".to_owned()));
        assert_eq!(completion.cancel(), (0..5, "he".to_owned()));
    }

    #[test]
    fn cycles_and_tracks_replaced_range() {
        let mut completion = Completion::from_sources("he", 2, [], ["hello", "help"]).unwrap();
        assert_eq!(completion.select_next(), (0..2, "hello".to_owned()));
        assert_eq!(completion.select_next(), (0..5, "help".to_owned()));
        assert_eq!(completion.select_next(), (0..4, "hello".to_owned()));
    }

    #[test]
    fn completes_the_word_around_the_cursor() {
        let completion = Completion::from_sources("say he now", 6, [], ["hello"]).unwrap();
        let (range, candidate) = {
            let mut completion = completion;
            completion.select_next()
        };
        assert_eq!(range, 4..6);
        assert_eq!(candidate, "hello");
    }

    #[test]
    fn single_character_prefix_completes_long_words() {
        assert!(Completion::from_sources("/", 1, ["/quit"], []).is_some());
        assert!(Completion::from_sources("l", 1, [], ["look"]).is_some());
        assert!(Completion::from_sources("h", 1, [], ["hi"]).is_none());
    }

    #[test]
    fn rejects_cursor_outside_text_and_whitespace() {
        assert!(Completion::from_sources("abc", 4, [], ["abcd"]).is_none());
        assert!(Completion::from_sources("abc ", 4, [], ["abcd"]).is_none());
        assert!(Completion::from_sources("a", 1, [], ["abcd"]).is_some());
        assert!(Completion::from_sources("ab", 2, [], ["abcd"]).is_some());
    }
}
