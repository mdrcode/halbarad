//! Shared text-to-line conversion for the shell.

use halbarad_input::truncate_to_bytes;
use halbarad_transcript::{LineKind, TranscriptLine};

/// Maximum bytes retained for one logical transcript line.
pub(crate) const MAX_TRANSCRIPT_LINE_BYTES: usize = 10_000;

/// Create an unbound transcript line, truncating only lines over the byte cap.
pub(crate) fn transcript_line(text: impl Into<String>, kind: LineKind) -> TranscriptLine {
    let mut text = text.into();
    if text.len() > MAX_TRANSCRIPT_LINE_BYTES {
        let end = truncate_to_bytes(&text, MAX_TRANSCRIPT_LINE_BYTES).len();
        text.truncate(end);
    }
    TranscriptLine::new(text, kind)
}

/// Split text into logical lines.
///
/// `\n` separates lines, and a trailing `\n` terminates the final line rather
/// than creating an extra blank line. Trailing `\r` characters are stripped
/// from each line. Empty text yields no lines.
pub(crate) fn split_lines(text: &str) -> Vec<&str> {
    text.split_terminator('\n')
        .map(|line| line.trim_end_matches('\r'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_transcript_lines_only_when_over_the_byte_cap() {
        let short = transcript_line("hello", LineKind::ServerOutput);
        assert_eq!(short.text(), "hello");

        let long = transcript_line(
            "x".repeat(MAX_TRANSCRIPT_LINE_BYTES + 50),
            LineKind::ServerOutput,
        );
        assert_eq!(long.text().len(), MAX_TRANSCRIPT_LINE_BYTES);
        assert_eq!(long.id(), None);

        let mut styled = String::from("\x1b[31m");
        styled.push_str(&"y".repeat(MAX_TRANSCRIPT_LINE_BYTES));
        styled.push_str("\x1b[0m");
        let styled = transcript_line(styled, LineKind::ServerOutput);
        assert!(styled.text().len() <= MAX_TRANSCRIPT_LINE_BYTES);
        assert!(styled.text().starts_with("\x1b[31m"));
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
