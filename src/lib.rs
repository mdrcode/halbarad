//! Halbarad client library.
//!
//! The architectural entry point is [`component_traits`]. Read that module before
//! reading any implementation.

pub mod component_traits;
pub mod demo;
pub mod shell;
pub mod tcp;
pub mod telnet;

pub use component_traits::*;
pub use demo::{DemoEngine, InMemoryConnection};
pub use halbarad_engine::{
    ConnectionEvent, EchoMode, EngineEvent, Prompt, PromptEchoPolicy, PromptLine, SessionEngine,
    ShellAction,
};
pub use shell::TerminalShell;
pub use tcp::TcpConnection;
pub use telnet::TelnetConnection;
