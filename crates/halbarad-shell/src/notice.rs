use std::collections::VecDeque;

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
        crate::text::split_lines(&self.text)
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

pub(crate) const NOTICE_QUEUE_CAPACITY: usize = 32;

pub(crate) struct NoticeQueue {
    notices: VecDeque<Notice>,
}

impl NoticeQueue {
    pub(crate) fn new() -> Self {
        Self {
            notices: VecDeque::with_capacity(NOTICE_QUEUE_CAPACITY),
        }
    }

    pub(crate) fn push(&mut self, notice: Notice) {
        if self.notices.len() == NOTICE_QUEUE_CAPACITY {
            self.notices.pop_front();
        }
        self.notices.push_back(notice);
    }

    pub(crate) fn drain(&mut self) -> Vec<Notice> {
        self.notices.drain(..).collect()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.notices.is_empty()
    }
}

impl Default for NoticeQueue {
    fn default() -> Self {
        Self::new()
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

    #[test]
    fn queue_preserves_fifo_order() {
        let mut queue = NoticeQueue::new();
        queue.push(Notice::info("first"));
        queue.push(Notice::warning("second"));
        let drained = queue.drain();
        assert_eq!(
            drained
                .iter()
                .map(|notice| notice.text.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert!(queue.is_empty());
    }

    #[test]
    fn queue_drops_oldest_when_full() {
        let mut queue = NoticeQueue::new();
        for index in 0..=NOTICE_QUEUE_CAPACITY {
            queue.push(Notice::info(index.to_string()));
        }
        let drained = queue.drain();
        assert_eq!(drained.len(), NOTICE_QUEUE_CAPACITY);
        assert_eq!(
            drained.first().map(|notice| notice.text.as_str()),
            Some("1")
        );
        assert_eq!(
            drained.last().map(|notice| notice.text.as_str()),
            Some(NOTICE_QUEUE_CAPACITY.to_string().as_str())
        );
        assert!(queue.is_empty());
    }
}
