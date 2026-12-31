//! User-owned play log materialization of the live transcript.

mod mud_jsonl;
mod service;

pub use mud_jsonl::{EncodeError, encode_line};
pub use service::{PlayLogObserver, PlayLogsOptions, PlayLogsService, QUEUE_CAPACITY};
