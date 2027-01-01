//! Shared text-to-line conversion for the shell.

use halbarad_text::{ansi, truncate_to_bytes};
use halbarad_transcript::{LineKind, TranscriptLine};

/// Maximum bytes retained for one logical transcript line.
pub(crate) const MAX_TRANSCRIPT_LINE_BYTES: usize = 10_000;

/// Whether text has no visible content after stripping terminal controls.
pub(crate) fn is_visually_blank(text: &str) -> bool {
    let (plain, _) = ansi::strip(text);
    plain.trim().is_empty()
}

/// Create an unbound transcript line, truncating only lines over the byte cap.
pub(crate) fn transcript_line(text: impl Into<String>, kind: LineKind) -> TranscriptLine {
    let mut text = text.into();
    if text.len() > MAX_TRANSCRIPT_LINE_BYTES {
        let end = truncate_to_bytes(&text, MAX_TRANSCRIPT_LINE_BYTES).len();
        text.truncate(end);
    }
    TranscriptLine::new(text, kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_visually_blank_lines() {
        assert!(is_visually_blank(""));
        assert!(is_visually_blank(" \t\n"));
        assert!(is_visually_blank("\x1b[31m\x1b[0m   "));
        assert!(!is_visually_blank("hello"));
        assert!(!is_visually_blank("\x1b[31mhello\x1b[0m"));
    }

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
}
