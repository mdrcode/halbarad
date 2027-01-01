//! Shared text measurement, wrapping, line splitting, and ANSI primitives.

pub mod ansi;
mod text;

pub use text::{
    char_width, display_width, grapheme_count, graphemes, split_lines, truncate_to_bytes,
    truncate_to_width, wrap_to_width,
};

/// Whether text has no visible content after stripping terminal controls and
/// trimming whitespace.
pub fn is_visually_blank(text: &str) -> bool {
    let (plain, _) = ansi::strip(text);
    plain.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_visually_blank_text() {
        assert!(is_visually_blank(""));
        assert!(is_visually_blank(" \t\n"));
        assert!(is_visually_blank("\x1b[31m\x1b[0m   "));
        assert!(!is_visually_blank("hello"));
        assert!(!is_visually_blank("\x1b[31mhello\x1b[0m"));
    }
}
