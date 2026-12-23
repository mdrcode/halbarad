//! Async Telnet adapter and typed connection events for Halbarad.
//!
//! The crate owns the `TelnetConnection` adapter and connection event
//! vocabulary. The synchronous protocol core lives in `halbarad-telnet`.

pub mod adapter;
pub mod events;
pub mod protocol;
pub mod types;

pub use adapter::TelnetConnection;
pub use events::{ConnectionEvent, ServerLine, ServerPrompt};
pub use protocol::{
    Origin, ProtocolEmitter, ProtocolEvent, ProtocolKind, ProtocolMeta, SessionEndDetail,
    SessionEndReason, SessionStart,
};
pub use types::TerminalSize;
