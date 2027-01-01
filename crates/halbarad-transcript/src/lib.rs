//! Committed display history shared by the shell, renderer, and future readers.

mod annotation;
mod line;
mod transcript;

pub use annotation::{Annotation, AnnotationNumber, AnnotationRender, AnnotationValue};
pub use line::{LineId, LineKind, NoticeLevel, Timestamp, TranscriptLine};
pub use transcript::{
    BindError, DEFAULT_TRANSCRIPT_MAX_LINES, Transcript, TranscriptLimitError, TranscriptObserver,
};
