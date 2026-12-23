use std::collections::VecDeque;
use std::error::Error;
use std::fmt;

use crate::{LineId, Timestamp, TranscriptLine};

/// Default maximum number of logical transcript lines retained.
pub const DEFAULT_TRANSCRIPT_MAX_LINES: usize = 10_000;

/// Failure when binding a line that already belongs to a transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindError {
    AlreadyBound,
}

impl fmt::Display for BindError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyBound => formatter.write_str("transcript line is already bound"),
        }
    }
}

impl Error for BindError {}

/// Failure when creating or reconfiguring a transcript with an invalid limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TranscriptLimitError {
    ZeroLines,
}

impl fmt::Display for TranscriptLimitError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroLines => formatter.write_str("transcript line limit must be at least 1"),
        }
    }
}

impl Error for TranscriptLimitError {}

/// Bounded logical transcript of committed lines, before terminal wrapping.
///
/// Retained text is stored exactly as rendered, including ANSI styling and OSC
/// sequences. Retention is bounded by logical line count; allocator overhead is
/// not counted.
#[derive(Debug, Clone)]
pub struct Transcript {
    lines: VecDeque<TranscriptLine>,
    max_lines: usize,
    next_line_id: u64,
}

impl Default for Transcript {
    fn default() -> Self {
        Self::new(DEFAULT_TRANSCRIPT_MAX_LINES).expect("default transcript line limit is nonzero")
    }
}

impl Transcript {
    /// Create a transcript retaining at most `max_lines` logical lines.
    pub fn new(max_lines: usize) -> Result<Self, TranscriptLimitError> {
        if max_lines == 0 {
            return Err(TranscriptLimitError::ZeroLines);
        }
        Ok(Self {
            lines: VecDeque::new(),
            max_lines,
            next_line_id: 1,
        })
    }

    /// Bind and append one line using the current wall-clock time.
    pub fn push(&mut self, line: TranscriptLine) -> Result<LineId, BindError> {
        self.push_at(line, Timestamp::now())
    }

    /// Bind and append one line with an explicit binding timestamp.
    pub fn push_at(
        &mut self,
        line: TranscriptLine,
        timestamp: Timestamp,
    ) -> Result<LineId, BindError> {
        self.ensure_unbound(&line)?;
        Ok(self.bind_and_retain(line, timestamp))
    }

    /// Bind and append lines in order using the current wall-clock time.
    ///
    /// The entire batch shares one timestamp. A batch containing an already
    /// bound line is rejected before anything is bound or retained.
    pub fn commit(
        &mut self,
        lines: impl IntoIterator<Item = TranscriptLine>,
    ) -> Result<(), BindError> {
        self.commit_at(lines, Timestamp::now())
    }

    /// Bind and append lines in order with an explicit batch timestamp.
    pub fn commit_at(
        &mut self,
        lines: impl IntoIterator<Item = TranscriptLine>,
        timestamp: Timestamp,
    ) -> Result<(), BindError> {
        let lines = lines.into_iter().collect::<Vec<_>>();
        for line in &lines {
            self.ensure_unbound(line)?;
        }
        for line in lines {
            self.bind_and_retain(line, timestamp);
        }
        Ok(())
    }

    /// Replace the retention limit and evict oldest lines if needed.
    pub fn set_limits(&mut self, max_lines: usize) -> Result<(), TranscriptLimitError> {
        if max_lines == 0 {
            return Err(TranscriptLimitError::ZeroLines);
        }
        self.max_lines = max_lines;
        while self.lines.len() > self.max_lines {
            self.lines.pop_front();
        }
        Ok(())
    }

    /// Iterate retained logical lines, oldest first.
    pub fn lines(&self) -> impl Iterator<Item = &TranscriptLine> {
        self.lines.iter()
    }

    /// Most recent committed line ID, including lines dropped by retention.
    pub fn last_id(&self) -> Option<LineId> {
        if self.next_line_id == 1 {
            None
        } else {
            Some(LineId(self.next_line_id - 1))
        }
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

    /// Clone the retained lines for an on-demand consumer.
    pub fn snapshot(&self) -> TranscriptSnapshot {
        TranscriptSnapshot {
            lines: self.lines.iter().cloned().collect(),
        }
    }

    fn ensure_unbound(&self, line: &TranscriptLine) -> Result<(), BindError> {
        if line.id().is_some() || line.timestamp().is_some() {
            return Err(BindError::AlreadyBound);
        }
        Ok(())
    }

    fn bind_and_retain(&mut self, mut line: TranscriptLine, timestamp: Timestamp) -> LineId {
        let id = LineId(self.next_line_id);
        self.next_line_id = self
            .next_line_id
            .checked_add(1)
            .expect("transcript line ID space exhausted");
        line.bind(id, timestamp);

        while self.lines.len() >= self.max_lines {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
        id
    }
}

/// Owned snapshot of retained transcript lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscriptSnapshot {
    lines: Vec<TranscriptLine>,
}

impl TranscriptSnapshot {
    /// Retained logical lines, oldest first.
    pub fn lines(&self) -> &[TranscriptLine] {
        &self.lines
    }

    /// Consume the snapshot and return its lines.
    pub fn into_lines(self) -> Vec<TranscriptLine> {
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
mod tests;
