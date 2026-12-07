//! Halbarad client library.
//!
//! The architectural entry point is [`component_traits`]. Read that module before
//! reading any implementation.

pub mod component_traits;
pub mod events;
pub mod shell;
pub mod tcp;
pub mod telnet;

pub use component_traits::*;
pub use events::ConnectionEvent;
pub use shell::{EchoEngine, InMemoryConnection, ShellAction, TerminalShell};
pub use tcp::TcpConnection;
pub use telnet::TelnetConnection;
