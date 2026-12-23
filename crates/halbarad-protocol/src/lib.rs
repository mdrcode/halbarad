//! Synchronous protocol and session-event vocabulary shared across Halbarad.
//!
//! This crate has no async or socket dependency. The synchronous Telnet
//! protocol core lives in `halbarad-telnet`, the async adapter in
//! `halbarad-connection`, and diagnostics implements the protocol journal
//! emission seam without coupling the transport adapter to the journal crate.

pub mod events;
pub mod protocol;
pub mod types;

pub use events::{ConnectionEvent, ServerLine, ServerPrompt};
pub use protocol::{
    Origin, ProtocolEmitter, ProtocolKind, ProtocolMeta, ProtocolObservation, SessionEndDetail,
    SessionEndReason, SessionStart,
};
pub use types::TerminalSize;
