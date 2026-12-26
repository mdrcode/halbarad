//! ANSI escape sequence scanning and SGR style helpers.

/// Reset style sequence appended when terminating styled output.
pub const RESET_STYLE: &str = "\x1b[0m";

/// One classified slice of ANSI-aware text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token<'a> {
    /// Printable text between escape or control sequences.
    Text(&'a str),
    /// ANSI Select Graphic Rendition sequence (`CSI ... m`).
    Sgr(&'a str),
    /// OSC 8 hyperlink sequence.
    Osc8(&'a str),
    /// Any other control character or escape/control sequence.
    Control,
}

/// Return the next classified token and the byte offset after it.
///
/// `index` must be a character boundary within `text`.
pub fn next_token(text: &str, index: usize) -> (Token<'_>, usize) {
    let bytes = text.as_bytes();
    if bytes[index] != 0x1b {
        let mut end = index;
        for (offset, ch) in text[index..].char_indices() {
            if ch == '\x1b' || ch.is_control() {
                end = index + offset;
                break;
            }
            end = index + offset + ch.len_utf8();
        }
        if end == index {
            let ch = text[index..]
                .chars()
                .next()
                .expect("valid character boundary");
            return (Token::Control, index + ch.len_utf8());
        }
        return (Token::Text(&text[index..end]), end);
    }

    if index + 1 >= bytes.len() {
        return (Token::Control, bytes.len());
    }

    match bytes[index + 1] {
        b'[' => csi_token(text, index),
        b']' => osc_token(text, index),
        b'P' | b'X' | b'^' | b'_' => string_control_token(text, index),
        _ => escape_token(text, index),
    }
}

/// Strip ANSI and non-whitespace control sequences from text.
///
/// Returns the plain text and whether any ANSI/control sequence was removed.
pub fn strip(text: &str) -> (String, bool) {
    let mut plain = String::with_capacity(text.len());
    let mut ansi = false;
    let mut index = 0;

    while index < text.len() {
        let (token, end) = next_token(text, index);
        match token {
            Token::Text(run) => plain.push_str(run),
            Token::Sgr(_) | Token::Osc8(_) => ansi = true,
            Token::Control => {
                let slice = &text[index..end];
                if slice.starts_with('\x1b') {
                    ansi = true;
                } else if let Some(ch) = slice.chars().next()
                    && slice.len() == ch.len_utf8()
                    && matches!(ch, '\n' | '\r' | '\t')
                {
                    plain.push(ch);
                } else {
                    ansi = true;
                }
            }
        }
        index = end;
    }

    (plain, ansi)
}

/// Apply one SGR sequence to the active accumulated style string.
///
/// Resets clear the active style; a sequence that starts a new style after a
/// reset replaces it; all other SGR sequences append to the active style.
pub fn apply_sgr(style: &mut String, sequence: &str) {
    let params = sequence
        .strip_prefix("\x1b[")
        .and_then(|sequence| sequence.strip_suffix('m'))
        .unwrap_or("");

    if params.is_empty() || params == "0" || params == "00" {
        style.clear();
        return;
    }

    if params.starts_with("0;") {
        style.clear();
    }
    style.push_str(sequence);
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

fn osc_token(text: &str, index: usize) -> (Token<'_>, usize) {
    let bytes = text.as_bytes();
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
    if terminated && bytes.get(index + 2) == Some(&b'8') && bytes.get(index + 3) == Some(&b';') {
        (Token::Osc8(&text[index..end]), end)
    } else {
        (Token::Control, end)
    }
}

fn string_control_token(text: &str, index: usize) -> (Token<'_>, usize) {
    let bytes = text.as_bytes();
    let mut end = index + 2;
    while end < bytes.len() {
        if bytes[end] == 0x1b && end + 1 < bytes.len() && bytes[end + 1] == b'\\' {
            end += 2;
            break;
        }
        end += 1;
    }
    (Token::Control, end)
}

fn escape_token(text: &str, index: usize) -> (Token<'_>, usize) {
    let bytes = text.as_bytes();
    let mut end = index + 1;
    while end < bytes.len() && (0x20..=0x2f).contains(&bytes[end]) {
        end += 1;
    }
    if end < bytes.len() {
        if (0x30..=0x7e).contains(&bytes[end]) {
            end += 1;
        } else {
            let ch = text[end..]
                .chars()
                .next()
                .expect("valid character boundary");
            end += ch.len_utf8();
        }
    }
    (Token::Control, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_csi_osc_and_dcs() {
        let (text, ansi) = strip("a\x1b[31mb\x1b[0m\x1b]0;title\x07c\x1bP1;2|payload\x1b\\d\n");
        assert_eq!(text, "abcd\n");
        assert!(ansi);
    }

    #[test]
    fn plain_text_preserves_whitespace_and_reports_no_ansi() {
        assert_eq!(strip("a\tb\r\nc"), ("a\tb\r\nc".to_owned(), false));
    }

    #[test]
    fn sgr_updates_clear_replace_and_append_style() {
        let mut style = String::new();
        apply_sgr(&mut style, "\x1b[31m");
        apply_sgr(&mut style, "\x1b[1m");
        assert_eq!(style, "\x1b[31m\x1b[1m");

        apply_sgr(&mut style, "\x1b[0;32m");
        assert_eq!(style, "\x1b[0;32m");

        apply_sgr(&mut style, "\x1b[0m");
        assert!(style.is_empty());
    }
}
