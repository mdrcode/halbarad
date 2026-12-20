//! Async Telnet adapter and typed connection events for Halbarad.
//!
//! The crate owns the `TelnetConnection` adapter and connection event
//! vocabulary. The synchronous protocol core lives in `halbarad-telnet` and is
//! re-exported as [`telnet`] for existing engine/shell imports.

pub mod adapter;
pub mod events;
pub mod protocol;
pub mod status;
pub mod types;

pub use adapter::TelnetConnection;
pub use events::{ConnectionEvent, ServerLine, ServerPrompt};
pub use halbarad_telnet as telnet;
pub use protocol::{
    Origin, ProtocolEmitter, ProtocolEvent, ProtocolKind, ProtocolMeta, SessionEndDetail,
    SessionEndReason, SessionStart,
};
pub use status::StatusEvent;
pub use types::TerminalSize;
