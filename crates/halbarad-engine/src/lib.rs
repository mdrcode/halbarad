//! Stateful MUD session engine and its event/action vocabulary.
//!
//! This crate owns Telnet session policy: readiness, ECHO/SGA state, password
//! prompts, extension state, and local engine commands. It is not a
//! transport-neutral gameplay engine: `SessionEngine` consumes
//! `halbarad_connection::ConnectionEvent` and Telnet vocabulary directly.
//!
//! `MudEngine` is a synchronous event/action port, not a transport abstraction.
//! A second transport is the trigger for protocol-neutral event types or a
//! shared vocabulary crate, not a reason to abstract preemptively.

pub mod actions;
pub mod commands;
pub mod events;
pub mod gmcp;
pub mod session;
pub mod traits;

pub use actions::{ShellAction, StatusEvent};
pub use commands::{
    LOCAL_COMMANDS, LocalCommand, LocalCommandSpec, local_command_help, local_command_names,
};
pub use events::{EngineEvent, PromptEchoPolicy};
pub use gmcp::{
    CharName, CharStatusVars, CharVitals, CommChannel, CommTalkerType, CommText, Conditions,
    GmcpView, Group, GroupChar, RoomChar, RoomChars, RoomInfo, RoomValue, VITALS_FIELDS,
    VitalsValue,
};
pub use session::{EchoMode, SessionEngine};
pub use traits::MudEngine;
