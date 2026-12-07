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

/// Wrap to at most `max` display cells per row without splitting a character.
///
/// A single character wider than `max` is kept intact in its own row. Control
/// sequence handling is intentionally absent; this is for plain-text lines.
pub fn wrap_to_width(text: &str, max: usize) -> Vec<String> {
    if max == 0 {
        return vec![String::new()];
    }

    let mut rows = vec![String::new()];
    let mut width = 0;

    for ch in text.chars() {
        let char_width = ch.width().unwrap_or(0);
        if width > 0 && width + char_width > max {
            rows.push(String::new());
            width = 0;
        }
        rows.last_mut().expect("rows is never empty").push(ch);
        width += char_width;
    }

    rows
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

    #[test]
    fn wraps_on_display_cells() {
        assert_eq!(
            wrap_to_width("abcdef", 3),
            vec!["abc".to_owned(), "def".to_owned()]
        );
        assert_eq!(
            wrap_to_width("a界b", 3),
            vec!["a界".to_owned(), "b".to_owned()]
        );
        assert_eq!(
            wrap_to_width("界界", 3),
            vec!["界".to_owned(), "界".to_owned()]
        );
        assert_eq!(wrap_to_width("", 5), vec![String::new()]);
    }
}
