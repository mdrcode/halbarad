//! Shared input delimiter semantics for submission and completion.

use std::ops::Range;

/// Single source of truth for compound-delimiter boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputSyntax {
    compound_delimiter: char,
}

impl InputSyntax {
    pub fn new(compound_delimiter: char) -> Self {
        Self { compound_delimiter }
    }

    /// Split a compound input line into trimmed, non-empty command fragments.
    pub fn split_commands(&self, line: &str) -> Vec<String> {
        if !line.contains(self.compound_delimiter) {
            return vec![line.to_owned()];
        }
        line.split(self.compound_delimiter)
            .map(str::trim)
            .filter(|command| !command.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Split text into non-empty word tokens on whitespace and the delimiter.
    pub fn words<'a>(&self, line: &'a str) -> impl Iterator<Item = &'a str> {
        let delimiter = self.compound_delimiter;
        line.split(move |ch: char| ch.is_whitespace() || ch == delimiter)
            .filter(|word| !word.is_empty())
    }

    /// Byte range of the word token containing the cursor.
    pub fn token_range(&self, text: &str, cursor: usize) -> Option<Range<usize>> {
        if cursor > text.len() || !text.is_char_boundary(cursor) {
            return None;
        }

        let start = text[..cursor]
            .rfind(|ch: char| self.is_word_boundary(ch))
            .map(|index| index + text[index..].chars().next().map_or(0, char::len_utf8))
            .unwrap_or(0);
        let end = text[cursor..]
            .find(|ch: char| self.is_word_boundary(ch))
            .map(|index| cursor + index)
            .unwrap_or(text.len());

        (start < end).then_some(start..end)
    }

    fn is_word_boundary(self, ch: char) -> bool {
        ch.is_whitespace() || ch == self.compound_delimiter
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compound_input_splits_trimmed_nonempty_segments() {
        let syntax = InputSyntax::new(';');
        assert_eq!(
            syntax.split_commands("look; score ; ;say hi"),
            ["look", "score", "say hi"]
        );
        assert_eq!(syntax.split_commands("say hi"), ["say hi"]);
        assert!(syntax.split_commands(" ; ").is_empty());
    }

    #[test]
    fn words_split_on_whitespace_and_the_compound_delimiter() {
        let syntax = InputSyntax::new(';');
        assert_eq!(
            syntax.words("look;score  ; say hi").collect::<Vec<_>>(),
            ["look", "score", "say", "hi"]
        );
        assert_eq!(
            InputSyntax::new('|').words("n|sh|flee").collect::<Vec<_>>(),
            ["n", "sh", "flee"]
        );
    }

    #[test]
    fn token_range_respects_delimiters_and_cursor_boundaries() {
        let syntax = InputSyntax::new(';');
        assert_eq!(syntax.token_range("n;sh;fle", 8), Some(5..8));
        assert_eq!(syntax.token_range("n;sh;flee", 10), None);
        assert_eq!(syntax.token_range("n;sh;flee", 4), Some(2..4));
        assert_eq!(syntax.token_range("n;sh;flee", 5), Some(5..9));
        assert_eq!(syntax.token_range("abc", 4), None);
        assert_eq!(syntax.token_range("abc ", 4), None);

        assert_eq!(InputSyntax::new('|').token_range("n|sh|fle", 8), Some(5..8));
        assert_eq!(
            InputSyntax::new('»').token_range("n»sh»fle", 10),
            Some(7..10)
        );
    }
}
