use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::ansi::{self, RESET_STYLE, Token};

/// Display width of one character in terminal cells.
pub fn char_width(ch: char) -> usize {
    ch.width().unwrap_or(0)
}

/// Number of grapheme clusters in `text`.
pub fn grapheme_count(text: &str) -> usize {
    graphemes(text).count()
}

/// Iterate over the grapheme clusters in `text`.
pub fn graphemes(text: &str) -> impl Iterator<Item = &str> + '_ {
    text.graphemes(true)
}

/// Split text into logical lines.
///
/// `\n` separates lines, and a trailing `\n` terminates the final line rather
/// than creating an extra blank line. Trailing `\r` characters are stripped
/// from each line. Empty text yields no lines.
pub fn split_lines(text: &str) -> Vec<&str> {
    text.split_terminator('\n')
        .map(|line| line.trim_end_matches('\r'))
        .collect()
}

/// Display width of a string in terminal cells.
///
/// ANSI SGR and OSC 8 hyperlink sequences are zero-width. Other escape/control
/// sequences are stripped by [`wrap_to_width`] and ignored here.
pub fn display_width(text: &str) -> usize {
    let mut index = 0;
    let mut width = 0;

    while index < text.len() {
        let (token, end) = ansi::next_token(text, index);
        if let Token::Text(run) = token {
            width += run.width();
        }
        index = end;
    }

    width
}

/// Truncate to at most `max` display cells without splitting a character.
///
/// ANSI SGR sequences before the cutoff are retained. This does not append a
/// reset; callers rendering arbitrary input should use [`wrap_to_width`], which
/// terminates styled lines.
pub fn truncate_to_width(text: &str, max: usize) -> &str {
    let mut width = 0;
    let mut index = 0;

    while index < text.len() {
        let (token, end) = ansi::next_token(text, index);
        if let Token::Text(run) = token {
            for (offset, grapheme) in run.grapheme_indices(true) {
                let grapheme_width = grapheme.width();
                if width + grapheme_width > max {
                    return &text[..index + offset];
                }
                width += grapheme_width;
            }
        }
        index = end;
    }

    text
}

/// Truncate to at most `max_bytes` UTF-8 bytes without splitting a token or grapheme.
///
/// ANSI SGR and OSC 8 sequences that start before the cutoff are kept whole.
/// This does not append a reset; callers rendering arbitrary input should use
/// [`wrap_to_width`], which terminates styled lines.
pub fn truncate_to_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }

    let mut index = 0;
    while index < text.len() {
        let (token, end) = ansi::next_token(text, index);
        if end > max_bytes {
            if let Token::Text(run) = token {
                let mut last = index;
                for (offset, grapheme) in run.grapheme_indices(true) {
                    let grapheme_end = index + offset + grapheme.len();
                    if grapheme_end > max_bytes {
                        break;
                    }
                    last = grapheme_end;
                }
                return &text[..last];
            }
            return &text[..index];
        }
        index = end;
    }
    text
}

/// Wrap to at most `max` display cells per row without splitting a character.
///
/// ANSI SGR and OSC 8 hyperlink sequences are preserved and ignored for width.
/// Other control sequences are stripped. The final row gets a reset if the line
/// used styling, so colors do not bleed into the next rendered line.
///
/// A single character wider than `max` is kept intact in its own row.
pub fn wrap_to_width(text: &str, max: usize) -> Vec<String> {
    if max == 0 {
        return vec![String::new()];
    }

    let mut rows = vec![String::new()];
    let mut width = 0;
    let mut styled = false;
    let mut index = 0;

    while index < text.len() {
        let (token, end) = ansi::next_token(text, index);
        match token {
            Token::Text(run) => {
                for grapheme in run.graphemes(true) {
                    let grapheme_width = grapheme.width();
                    if width > 0 && width + grapheme_width > max {
                        rows.push(String::new());
                        width = 0;
                    }
                    rows.last_mut()
                        .expect("rows is never empty")
                        .push_str(grapheme);
                    width += grapheme_width;
                }
            }
            Token::Sgr(sequence) => {
                rows.last_mut()
                    .expect("rows is never empty")
                    .push_str(sequence);
                styled = true;
            }
            Token::Osc8(sequence) => {
                rows.last_mut()
                    .expect("rows is never empty")
                    .push_str(sequence);
            }
            Token::Control => {}
        }
        index = end;
    }

    if styled {
        let last = rows.last_mut().expect("rows is never empty");
        if !last.ends_with(RESET_STYLE) {
            last.push_str(RESET_STYLE);
        }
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
    fn measures_grapheme_clusters_as_single_cells() {
        for emoji in ["👍🏽", "👨‍👩‍👧‍👦", "🇺🇸", "❤️"] {
            assert_eq!(display_width(emoji), 2, "{emoji:?}");
        }
        assert_eq!(display_width("a👨‍👩‍👧‍👦b"), 4);
    }

    #[test]
    fn truncation_and_wrapping_keep_graphemes_intact() {
        let family = "👨‍👩‍👧‍👦";
        assert_eq!(truncate_to_width(&format!("a{family}b"), 2), "a");
        assert_eq!(
            truncate_to_width(&format!("a{family}b"), 3),
            format!("a{family}")
        );
        assert_eq!(
            wrap_to_width(&format!("a{family}b"), 3),
            vec![format!("a{family}"), "b".to_owned()]
        );
    }

    #[test]
    fn measures_styled_text_without_escape_cells() {
        assert_eq!(display_width("\x1b[31mred\x1b[0m"), 3);
        assert_eq!(display_width("\x1b[2Jhidden"), 6);
        assert_eq!(
            display_width("\x1b]8;;https://example.com\x07link\x1b]8;;\x07"),
            4
        );
    }

    #[test]
    fn truncates_on_character_boundaries() {
        assert_eq!(truncate_to_width("a界b", 2), "a");
        assert_eq!(truncate_to_width("abc", 8), "abc");
        assert_eq!(truncate_to_width("界", 1), "");
        assert_eq!(truncate_to_width("\x1b[31mabc\x1b[0m", 2), "\x1b[31mab");
    }

    #[test]
    fn truncates_to_byte_budget_without_splitting_tokens_or_graphemes() {
        assert_eq!(truncate_to_bytes("abc", 8), "abc");
        assert_eq!(truncate_to_bytes("a界b", 4), "a界");
        assert_eq!(truncate_to_bytes("a界b", 3), "a");

        let family = "👨‍👩‍👧‍👦";
        let text = format!("a{family}b");
        assert_eq!(truncate_to_bytes(&text, 2), "a");
        assert_eq!(
            truncate_to_bytes(&text, 1 + family.len()),
            format!("a{family}")
        );

        let styled = "\x1b[31mabc\x1b[0m";
        assert_eq!(truncate_to_bytes(styled, 7), "\x1b[31mab");
        assert_eq!(truncate_to_bytes(styled, 6), "\x1b[31ma");
        assert_eq!(truncate_to_bytes(styled, 4), "");

        let link = "\x1b]8;;https://example.com\x07link\x1b]8;;\x07";
        let open_len = "\x1b]8;;https://example.com\x07".len();
        assert_eq!(truncate_to_bytes(link, open_len + 2), &link[..open_len + 2]);
        assert_eq!(truncate_to_bytes(link, open_len - 1), "");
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

    #[test]
    fn wraps_styled_text_and_terminates_style() {
        assert_eq!(
            wrap_to_width("\x1b[31mabcdef\x1b[0m", 3),
            vec!["\x1b[31mabc".to_owned(), "def\x1b[0m".to_owned()]
        );
        assert_eq!(
            wrap_to_width("\x1b[31mabcdef", 3),
            vec!["\x1b[31mabc".to_owned(), "def\x1b[0m".to_owned()]
        );
    }

    #[test]
    fn strips_non_sgr_controls() {
        assert_eq!(wrap_to_width("a\x1b[2Jb", 5), vec!["ab".to_owned()]);
        assert_eq!(
            wrap_to_width("\x1b]0;title\x07text", 5),
            vec!["text".to_owned()]
        );
    }

    #[test]
    fn preserves_osc8_hyperlinks() {
        let link = "\x1b]8;;https://example.com\x07link\x1b]8;;\x07";
        assert_eq!(wrap_to_width(link, 5), vec![link.to_owned()]);
        assert_eq!(display_width(link), 4);
        assert_eq!(
            wrap_to_width(&format!("{link} more"), 5),
            vec![format!("{link} "), "more".to_owned()]
        );
    }

    #[test]
    fn splits_text_payloads_into_complete_lines() {
        assert!(split_lines("").is_empty());
        assert_eq!(split_lines("alpha"), ["alpha"]);
        assert_eq!(split_lines("alpha\n"), ["alpha"]);
        assert_eq!(split_lines("alpha\r\n"), ["alpha"]);
        assert_eq!(split_lines("alpha\nbeta"), ["alpha", "beta"]);
        assert_eq!(split_lines("alpha\r\nbeta\r\n"), ["alpha", "beta"]);
        assert_eq!(split_lines("alpha\n\n"), ["alpha", ""]);
        assert_eq!(split_lines("alpha\r"), ["alpha"]);
        assert_eq!(split_lines("\n"), [""]);
        assert_eq!(split_lines("\n\n"), ["", ""]);
    }
}
