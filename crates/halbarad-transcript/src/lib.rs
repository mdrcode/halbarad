//! Committed display history shared by the shell, renderer, and future readers.

mod line;
mod transcript;

pub use line::{LineId, LineKind, NoticeLevel, Timestamp, TranscriptLine};
pub use transcript::{
    BindError, DEFAULT_TRANSCRIPT_MAX_BYTES, DEFAULT_TRANSCRIPT_MAX_LINES, Transcript,
    TranscriptCommit, TranscriptSnapshot,
};
