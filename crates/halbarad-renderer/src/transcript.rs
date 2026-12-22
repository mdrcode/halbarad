use std::collections::VecDeque;

/// Default maximum number of logical transcript lines retained by the renderer.
pub const DEFAULT_TRANSCRIPT_MAX_LINES: usize = 10_000;
/// Default maximum number of logical line bytes retained by the renderer.
pub const DEFAULT_TRANSCRIPT_MAX_BYTES: usize = 8 * 1024 * 1024;

/// App-owned logical transcript: finished history lines as committed, before
/// terminal-width wrapping.
///
/// This is the queryable source for resize replay and future AI/search
/// consumers. It stores the exact committed strings, including ANSI styling
/// and OSC sequences, and bounds retained memory by both line count and the
/// sum of line content bytes. Allocator overhead is not included.
#[derive(Debug, Clone)]
pub struct Transcript {
    lines: VecDeque<String>,
    bytes: usize,
    max_lines: usize,
    max_bytes: usize,
}

impl Default for Transcript {
    fn default() -> Self {
        Self::new(DEFAULT_TRANSCRIPT_MAX_LINES, DEFAULT_TRANSCRIPT_MAX_BYTES)
    }
}

impl Transcript {
    /// Create a transcript bounded by a maximum line count and total content
    /// bytes.
    pub fn new(max_lines: usize, max_bytes: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            max_lines,
            max_bytes,
        }
    }

    /// Append one logical line, evicting the oldest lines to stay within the
    /// configured bounds.
    ///
    /// A single line larger than the byte budget is not retained. Existing
    /// lines are left intact in that case.
    pub fn push(&mut self, line: String) {
        let line_bytes = line.len();
        if self.max_lines == 0 || line_bytes > self.max_bytes {
            return;
        }

        while self.lines.len() >= self.max_lines || self.bytes + line_bytes > self.max_bytes {
            let Some(oldest) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= oldest.len();
        }

        self.bytes += line_bytes;
        self.lines.push_back(line);
    }

    /// Replace the retention limits and evict oldest lines if the transcript
    /// now exceeds them.
    pub fn set_limits(&mut self, max_lines: usize, max_bytes: usize) {
        self.max_lines = max_lines;
        self.max_bytes = max_bytes;
        while self.lines.len() > self.max_lines || self.bytes > self.max_bytes {
            let Some(oldest) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= oldest.len();
        }
    }

    /// Append logical lines in order.
    pub fn extend(&mut self, lines: impl IntoIterator<Item = String>) {
        for line in lines {
            self.push(line);
        }
    }

    /// Iterate retained logical lines, oldest first.
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().map(String::as_str)
    }

    /// Maximum retained logical lines.
    pub fn max_lines(&self) -> usize {
        self.max_lines
    }

    /// Number of retained logical lines.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Whether no logical lines are retained.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Sum of retained logical line content bytes.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Clone the retained lines for an on-demand consumer such as AI context.
    pub fn snapshot(&self) -> TranscriptSnapshot {
        TranscriptSnapshot {
            lines: self.lines.iter().cloned().collect(),
        }
    }
}

/// Owned snapshot of the app-owned logical transcript.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscriptSnapshot {
    lines: Vec<String>,
}

impl TranscriptSnapshot {
    /// Retained logical lines, oldest first.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Consume the snapshot and return its lines.
    pub fn into_lines(self) -> Vec<String> {
        self.lines
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_oldest_lines_when_line_limit_is_exceeded() {
        let mut transcript = Transcript::new(2, 100);
        transcript.extend(["one".to_owned(), "two".to_owned(), "three".to_owned()]);

        assert_eq!(
            transcript.lines().collect::<Vec<_>>(),
            ["two".to_owned(), "three".to_owned()]
        );
        assert_eq!(transcript.len(), 2);
        assert_eq!(transcript.bytes(), "two".len() + "three".len());
    }

    #[test]
    fn evicts_oldest_lines_when_byte_limit_is_exceeded() {
        let mut transcript = Transcript::new(10, 7);
        transcript.extend(["abc".to_owned(), "defg".to_owned(), "hi".to_owned()]);

        assert_eq!(
            transcript.lines().collect::<Vec<_>>(),
            ["defg".to_owned(), "hi".to_owned()]
        );
        assert_eq!(transcript.bytes(), 6);
    }

    #[test]
    fn set_limits_evicts_oldest_lines_when_shrunk() {
        let mut transcript = Transcript::new(10, 100);
        transcript.extend(["one".to_owned(), "two".to_owned(), "three".to_owned()]);

        transcript.set_limits(2, 100);
        assert_eq!(
            transcript.lines().collect::<Vec<_>>(),
            ["two".to_owned(), "three".to_owned()]
        );

        transcript.set_limits(10, 5);
        assert_eq!(transcript.lines().collect::<Vec<_>>(), ["three".to_owned()]);
        assert_eq!(transcript.bytes(), "three".len());
    }

    #[test]
    fn byte_limit_counts_style_and_osc_bytes() {
        let styled = "\x1b[31mab\x1b[0m";
        let mut transcript = Transcript::new(10, styled.len() - 1);
        transcript.push(styled.to_owned());

        assert!(transcript.is_empty());
        assert_eq!(transcript.bytes(), 0);
    }

    #[test]
    fn oversized_line_is_dropped_without_evicting_existing_lines() {
        let mut transcript = Transcript::new(10, 4);
        transcript.extend(["one".to_owned(), "five!".to_owned()]);

        assert_eq!(transcript.lines().collect::<Vec<_>>(), ["one".to_owned()]);
        assert_eq!(transcript.bytes(), 3);
    }

    #[test]
    fn zero_line_limit_retains_nothing() {
        let mut transcript = Transcript::new(0, 100);
        transcript.push("one".to_owned());
        assert!(transcript.is_empty());
        assert_eq!(transcript.bytes(), 0);
    }

    #[test]
    fn default_transcript_enforces_its_line_bound() {
        let mut transcript = Transcript::default();
        let total = DEFAULT_TRANSCRIPT_MAX_LINES + 2;
        for index in 0..total {
            transcript.push(format!("line-{index}"));
        }

        assert_eq!(transcript.len(), DEFAULT_TRANSCRIPT_MAX_LINES);
        assert_eq!(transcript.lines().next(), Some("line-2"));
        let last = format!("line-{}", total - 1);
        assert_eq!(transcript.lines().last(), Some(last.as_str()));
    }

    #[test]
    fn snapshot_is_an_independent_owned_copy() {
        let mut transcript = Transcript::new(10, 100);
        transcript.extend(["one".to_owned(), "two".to_owned()]);
        let snapshot = transcript.snapshot();
        transcript.push("three".to_owned());

        assert_eq!(snapshot.lines(), &["one".to_owned(), "two".to_owned()][..]);
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot.into_lines(), ["one".to_owned(), "two".to_owned()]);
    }
}
