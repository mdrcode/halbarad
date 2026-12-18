//! Stateful MUD session engine and its event/action vocabulary.
//!
//! This crate owns Telnet session policy: readiness, ECHO/SGA state, password
//! prompts, extension state, and local engine commands. `TelnetEngine`
//! consumes `halbarad_connection::ConnectionEvent` and Telnet vocabulary
//! directly.
//!
//! `Engine` is a synchronous event/action port with no I/O or async code.

pub mod actions;
pub mod events;
pub mod telnet;
pub mod traits;

pub use actions::{CompletionHint, EngineAction};
pub use events::EngineEvent;
pub use telnet::{EchoMode, TelnetEngine};
pub use traits::Engine;
