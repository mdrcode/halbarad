//! Stateful MUD session engine and its event/action vocabulary.
//!
//! This crate owns Telnet session policy: readiness, ECHO/SGA state, password
//! prompts, extension state, and local engine commands. `SessionEngine`
//! consumes `halbarad_connection::ConnectionEvent` and Telnet vocabulary
//! directly.
//!
//! `MudEngine` is a synchronous event/action port with no I/O or async code.

pub mod actions;
pub mod events;
pub mod session;
pub mod traits;

pub use actions::EngineAction;
pub use events::EngineEvent;
pub use session::{EchoMode, SessionEngine};
pub use traits::MudEngine;
