//! Connection ports and async adapters for Halbarad.
//!
//! The crate owns the shell-facing `MudConnection` seam and the async Telnet
//! adapter. The synchronous protocol core lives in `halbarad-telnet` and is
//! re-exported as [`telnet`] for existing engine/shell imports.

pub mod adapter;
pub mod events;
pub mod protocol;
pub mod status;
pub mod traits;

pub use adapter::TelnetConnection;
pub use events::{ConnectionEvent, ServerLine, ServerPrompt};
pub use halbarad_telnet as telnet;
pub use protocol::{
    Origin, ProtocolEmitter, ProtocolEvent, ProtocolKind, ProtocolMeta, SessionEndReason,
    SessionStart,
};
pub use status::StatusEvent;
pub use traits::{MudConnection, TerminalSize};
