use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use crate::{LineId, Timestamp, TranscriptLine};

/// Default maximum number of logical transcript lines retained.
pub const DEFAULT_TRANSCRIPT_MAX_LINES: usize = 10_000;
/// Default maximum total logical line content bytes retained.
pub const DEFAULT_TRANSCRIPT_MAX_BYTES: usize = 8 * 1024 * 1024;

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

/// Bounded logical transcript of committed lines, before terminal wrapping.
///
/// Retained text is stored exactly as rendered, including ANSI styling and OSC
/// sequences. Memory is bounded by logical line count and content bytes;
/// allocator overhead is not counted.
#[derive(Debug, Clone)]
pub struct Transcript {
    lines: VecDeque<Arc<TranscriptLine>>,
    bytes: usize,
    max_lines: usize,
    max_bytes: usize,
    next_line_id: u64,
}

impl Default for Transcript {
    fn default() -> Self {
        Self::new(DEFAULT_TRANSCRIPT_MAX_LINES, DEFAULT_TRANSCRIPT_MAX_BYTES)
    }
}

impl Transcript {
    /// Create a transcript bounded by line count and content bytes.
    pub fn new(max_lines: usize, max_bytes: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            bytes: 0,
            max_lines,
            max_bytes,
            next_line_id: 1,
        }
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
        Ok(self.bind_and_retain(line, timestamp).0)
    }

    /// Bind and append lines in order using the current wall-clock time.
    ///
    /// Returns the bound commit delta, including lines that were immediately
    /// evicted by retention. The entire batch shares one timestamp. A batch
    /// containing an already bound line is rejected before anything is bound
    /// or retained.
    pub fn commit(
        &mut self,
        lines: impl IntoIterator<Item = TranscriptLine>,
    ) -> Result<TranscriptCommit, BindError> {
        self.commit_at(lines, Timestamp::now())
    }

    /// Bind and append lines in order with an explicit batch timestamp.
    ///
    /// Returns the bound commit delta, including lines that were immediately
    /// evicted by retention.
    pub fn commit_at(
        &mut self,
        lines: impl IntoIterator<Item = TranscriptLine>,
        timestamp: Timestamp,
    ) -> Result<TranscriptCommit, BindError> {
        let lines = lines.into_iter().collect::<Vec<_>>();
        for line in &lines {
            self.ensure_unbound(line)?;
        }
        let mut committed = Vec::with_capacity(lines.len());
        let mut first_id = None;
        let mut last_id = None;
        for line in lines {
            let (id, line) = self.bind_and_retain(line, timestamp);
            first_id.get_or_insert(id);
            last_id = Some(id);
            committed.push(line);
        }
        Ok(TranscriptCommit {
            lines: committed,
            first_id,
            last_id,
        })
    }

    /// Replace the retention limits and evict oldest lines if needed.
    pub fn set_limits(&mut self, max_lines: usize, max_bytes: usize) {
        self.max_lines = max_lines;
        self.max_bytes = max_bytes;
        while self.lines.len() > self.max_lines || self.bytes > self.max_bytes {
            let Some(oldest) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= oldest.text().len();
        }
    }

    /// Iterate retained logical lines, oldest first.
    pub fn lines(&self) -> impl Iterator<Item = &TranscriptLine> {
        self.lines.iter().map(|line| line.as_ref())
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

    /// Maximum retained logical line content bytes.
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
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

    /// Clone the retained lines for an on-demand consumer.
    pub fn snapshot(&self) -> TranscriptSnapshot {
        TranscriptSnapshot {
            lines: self
                .lines
                .iter()
                .map(|line| line.as_ref().clone())
                .collect(),
        }
    }

    fn ensure_unbound(&self, line: &TranscriptLine) -> Result<(), BindError> {
        if line.id().is_some() || line.timestamp().is_some() {
            return Err(BindError::AlreadyBound);
        }
        Ok(())
    }

    fn bind_and_retain(
        &mut self,
        mut line: TranscriptLine,
        timestamp: Timestamp,
    ) -> (LineId, Arc<TranscriptLine>) {
        let id = LineId(self.next_line_id);
        self.next_line_id = self
            .next_line_id
            .checked_add(1)
            .expect("transcript line ID space exhausted");
        line.bind(id, timestamp);

        let line_bytes = line.text().len();
        let line = Arc::new(line);
        if self.max_lines == 0 || line_bytes > self.max_bytes {
            return (id, line);
        }

        while self.lines.len() >= self.max_lines || self.bytes + line_bytes > self.max_bytes {
            let Some(oldest) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= oldest.text().len();
        }

        self.bytes += line_bytes;
        self.lines.push_back(Arc::clone(&line));
        (id, line)
    }
}

/// Bound lines produced by one [`Transcript::commit`] call.
///
/// This is the committed delta for immediate display. It includes every line
/// bound by the commit, even when retention immediately evicts it from the
/// retained transcript.
#[derive(Clone, Debug)]
pub struct TranscriptCommit {
    lines: Vec<Arc<TranscriptLine>>,
    first_id: Option<LineId>,
    last_id: Option<LineId>,
}

impl TranscriptCommit {
    /// Newly committed lines in order.
    pub fn lines(&self) -> impl ExactSizeIterator<Item = &TranscriptLine> {
        self.lines.iter().map(|line| line.as_ref())
    }

    /// Number of lines bound by the commit.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Whether the commit contained no lines.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// First line ID in the commit, if non-empty.
    pub fn first_id(&self) -> Option<LineId> {
        self.first_id
    }

    /// Last line ID in the commit, if non-empty.
    pub fn last_id(&self) -> Option<LineId> {
        self.last_id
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
