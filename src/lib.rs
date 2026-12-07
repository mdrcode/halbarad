//! Halbarad client library.
//!
//! The architectural entry point is [`component_traits`]. Read that module before
//! reading any implementation.

pub mod component_traits;
pub mod engine;
pub mod events;
pub mod shell;
pub mod tcp;
pub mod telnet;

pub use component_traits::*;
pub use engine::{EchoMode, SessionEngine};
pub use events::{ConnectionEvent, EngineEvent};
pub use shell::{InMemoryConnection, ShellAction, TerminalShell};
pub use tcp::TcpConnection;
pub use telnet::TelnetConnection;
