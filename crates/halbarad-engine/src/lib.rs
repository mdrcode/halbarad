//! Stateful MUD session engine and its event/action vocabulary.
//!
//! This crate owns transport-independent session policy: readiness, Telnet
//! echo state, password prompts, extension state, and local engine commands.

pub mod actions;
pub mod events;
pub mod session;

pub use actions::ShellAction;
pub use events::{ConnectionEvent, EngineEvent, Prompt, PromptEchoPolicy, PromptLine};
pub use halbarad_telnet::CharacterEncoding;
pub use session::{EchoMode, SessionEngine};

/// The pure semantic state machine for the client.
///
/// No I/O, no async, no terminal access. Feed it connection/UI events and receive
/// actions for the shell to apply. It should be trivially testable.
pub trait MudEngine {
    type Event;
    type Action;

    /// Apply one event and return the actions it produced.
    fn apply(&mut self, event: Self::Event) -> Vec<Self::Action>;
}
