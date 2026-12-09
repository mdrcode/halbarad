//! Stateful MUD session engine and its event/action vocabulary.
//!
//! This crate owns transport-independent session policy: readiness, Telnet
//! echo state, password prompts, extension state, and local engine commands.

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
    GmcpView, Group, GroupChar, RoomChar, RoomChars, RoomValue, VITALS_FIELDS, VitalsValue,
};
pub use session::{EchoMode, SessionEngine};
pub use traits::MudEngine;
