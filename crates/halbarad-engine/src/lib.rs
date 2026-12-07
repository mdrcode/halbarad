//! Stateful MUD session engine and its event/action vocabulary.
//!
//! This crate owns transport-independent session policy: readiness, Telnet
//! echo state, password prompts, extension state, and local engine commands.

pub mod actions;
pub mod events;
pub mod session;
pub mod traits;

pub use actions::ShellAction;
pub use events::{ConnectionEvent, EngineEvent, Prompt, PromptEchoPolicy, PromptLine};
pub use halbarad_telnet::CharacterEncoding;
pub use session::{EchoMode, SessionEngine};
pub use traits::MudEngine;
