//! Halbarad client library.
//!
//! The shell, connection adapters, and demo transport live here. The engine is
//! implemented by `halbarad-engine`; terminal plumbing lives in
//! `halbarad-renderer` and Telnet protocol handling in `halbarad-telnet`.

pub mod connection;
pub mod demo;
pub mod shell;
pub mod tcp;
pub mod telnet;

pub use connection::{MudConnection, TerminalSize};
pub use demo::{DemoEngine, InMemoryConnection};
pub use halbarad_engine::{
    ConnectionEvent, EchoMode, EngineEvent, MudEngine, Prompt, PromptEchoPolicy, PromptLine,
    SessionEngine, ShellAction,
};
pub use shell::TerminalShell;
pub use tcp::TcpConnection;
pub use telnet::TelnetConnection;
