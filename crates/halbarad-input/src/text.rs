use unicode_width::UnicodeWidthChar;

const RESET_STYLE: &str = "\x1b[0m";

/// Display width of a string in terminal cells.
///
/// ANSI SGR and OSC 8 hyperlink sequences are zero-width. Other escape/control
/// sequences are stripped by [`wrap_to_width`] and ignored here.
pub fn display_width(text: &str) -> usize {
    let mut index = 0;
    let mut width = 0;

    while index < text.len() {
        let (token, end) = next_token(text, index);
        if let Token::Char(ch) = token {
            width += ch.width().unwrap_or(0);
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
        let (token, end) = next_token(text, index);
        if let Token::Char(ch) = token {
            let char_width = ch.width().unwrap_or(0);
            if width + char_width > max {
                return &text[..index];
            }
            width += char_width;
        }
        index = end;
    }

    text
}

/// Right-align text in a fixed display width, preserving ANSI sequences.
pub fn right_align(text: &str, width: usize) -> String {
    let text = truncate_to_width(text, width);
    let used = display_width(text);
    if used >= width {
        return text.to_owned();
    }
    let mut line = " ".repeat(width - used);
    line.push_str(text);
    line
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
        let (token, end) = next_token(text, index);
        match token {
            Token::Char(ch) => {
                let char_width = ch.width().unwrap_or(0);
                if width > 0 && width + char_width > max {
                    rows.push(String::new());
                    width = 0;
                }
                rows.last_mut().expect("rows is never empty").push(ch);
                width += char_width;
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

enum Token<'a> {
    Char(char),
    Sgr(&'a str),
    Osc8(&'a str),
    Control,
}

fn next_token(text: &str, index: usize) -> (Token<'_>, usize) {
    let bytes = text.as_bytes();
    if bytes[index] != 0x1b {
        let ch = text[index..]
            .chars()
            .next()
            .expect("valid character boundary");
        let end = index + ch.len_utf8();
        if ch.is_control() {
            (Token::Control, end)
        } else {
            (Token::Char(ch), end)
        }
    } else if index + 1 >= bytes.len() {
        (Token::Control, bytes.len())
    } else {
        match bytes[index + 1] {
            b'[' => csi_token(text, index),
            b']' => {
                let mut end = index + 2;
                let mut terminated = false;
                while end < bytes.len() {
                    if bytes[end] == 0x07 {
                        end += 1;
                        terminated = true;
                        break;
                    }
                    if bytes[end] == 0x1b && end + 1 < bytes.len() && bytes[end + 1] == b'\\' {
                        end += 2;
                        terminated = true;
                        break;
                    }
                    end += 1;
                }
                if terminated
                    && bytes.get(index + 2) == Some(&b'8')
                    && bytes.get(index + 3) == Some(&b';')
                {
                    (Token::Osc8(&text[index..end]), end)
                } else {
                    (Token::Control, end)
                }
            }
            _ => {
                let next = text[index + 1..]
                    .chars()
                    .next()
                    .expect("valid character boundary");
                (Token::Control, index + 1 + next.len_utf8())
            }
        }
    }
}

fn csi_token(text: &str, index: usize) -> (Token<'_>, usize) {
    let bytes = text.as_bytes();
    let mut end = index + 2;

    while end < bytes.len() && (0x20..=0x3f).contains(&bytes[end]) {
        end += 1;
    }

    if end < bytes.len() && (0x40..=0x7e).contains(&bytes[end]) {
        let sequence_end = end + 1;
        if bytes[end] == b'm' {
            (Token::Sgr(&text[index..sequence_end]), sequence_end)
        } else {
            (Token::Control, sequence_end)
        }
    } else {
        (Token::Control, bytes.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_wide_characters() {
        assert_eq!(display_width("a界"), 3);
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
}
