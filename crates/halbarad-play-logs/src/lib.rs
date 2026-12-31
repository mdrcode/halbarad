//! User-owned play log materialization and rendering of the live transcript.

mod mud_jsonl;
mod render;
mod service;

pub use mud_jsonl::{EncodeError, encode_line};
pub use render::{
    RenderError, Template, render_jsonl, render_transcript, render_transcript_to_temp,
};
pub use service::{PlayLogObserver, PlayLogsOptions, PlayLogsService, QUEUE_CAPACITY};
