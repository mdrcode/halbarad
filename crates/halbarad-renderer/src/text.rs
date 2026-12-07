use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Display width of a string in terminal cells.
pub fn display_width(text: &str) -> usize {
    text.width()
}

/// Truncate to at most `max` display cells without splitting a character.
pub fn truncate_to_width(text: &str, max: usize) -> &str {
    let mut width = 0;
    for (index, ch) in text.char_indices() {
        let char_width = ch.width().unwrap_or(0);
        if width + char_width > max {
            return &text[..index];
        }
        width += char_width;
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_wide_characters() {
        assert_eq!(display_width("a界"), 3);
    }

    #[test]
    fn truncates_on_character_boundaries() {
        assert_eq!(truncate_to_width("a界b", 2), "a");
        assert_eq!(truncate_to_width("abc", 8), "abc");
        assert_eq!(truncate_to_width("界", 1), "");
    }
}
