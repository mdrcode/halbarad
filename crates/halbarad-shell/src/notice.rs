use halbarad_text::split_lines;
use halbarad_transcript::{LineKind, NoticeLevel, TranscriptLine};

use crate::text::transcript_line;

const WARNING_STYLE: &str = "\x1b[33m";
const ERROR_STYLE: &str = "\x1b[31m";
const RESET_STYLE: &str = "\x1b[0m";

/// A player-facing notice owned by the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub level: NoticeLevel,
    pub text: String,
}

impl Notice {
    pub fn new(level: NoticeLevel, text: impl Into<String>) -> Self {
        Self {
            level,
            text: text.into(),
        }
    }

    pub fn info(text: impl Into<String>) -> Self {
        Self::new(NoticeLevel::Info, text)
    }

    pub fn warning(text: impl Into<String>) -> Self {
        Self::new(NoticeLevel::Warning, text)
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self::new(NoticeLevel::Error, text)
    }

    pub(crate) fn styled_lines(&self) -> Vec<String> {
        let style = match self.level {
            NoticeLevel::Info => None,
            NoticeLevel::Warning => Some(WARNING_STYLE),
            NoticeLevel::Error => Some(ERROR_STYLE),
        };
        split_lines(&self.text)
            .into_iter()
            .map(|line| match style {
                Some(style) => format!("{style}{line}{RESET_STYLE}"),
                None => line.to_owned(),
            })
            .collect()
    }

    pub(crate) fn transcript_lines(&self) -> Vec<TranscriptLine> {
        let kind = LineKind::ClientNotice { level: self.level };
        self.styled_lines()
            .into_iter()
            .map(|text| transcript_line(text, kind))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructors_set_level_and_text() {
        assert_eq!(
            Notice::info("plain"),
            Notice {
                level: NoticeLevel::Info,
                text: "plain".to_owned()
            }
        );
        assert_eq!(Notice::warning("careful").level, NoticeLevel::Warning);
        assert_eq!(Notice::error("bad").level, NoticeLevel::Error);
    }

    #[test]
    fn styles_lines_by_severity() {
        assert_eq!(
            Notice::info("plain\r\nnext").styled_lines(),
            ["plain", "next"]
        );
        assert_eq!(
            Notice::warning("careful\r\nagain").styled_lines(),
            ["\x1b[33mcareful\x1b[0m", "\x1b[33magain\x1b[0m"]
        );
        assert_eq!(Notice::error("bad").styled_lines(), ["\x1b[31mbad\x1b[0m"]);
        assert_eq!(Notice::info("plain\n").styled_lines(), ["plain"]);
        assert!(Notice::info("").styled_lines().is_empty());
    }
}
