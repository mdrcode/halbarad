//! Halbarad client library.
//!
//! The shell and demo transport live here. Connection ports and adapters live in
//! `halbarad-connection`; the engine is implemented by `halbarad-engine`; terminal
//! plumbing lives in `halbarad-renderer`.

pub mod demo;

pub use demo::{DemoEngine, InMemoryConnection};
pub use halbarad_connection::{
    ConnectionEvent, MudConnection, Prompt, PromptLine, TcpConnection, TelnetConnection,
    TerminalSize,
};
pub use halbarad_engine::{
    EchoMode, EngineEvent, MudEngine, PromptEchoPolicy, SessionEngine, ShellAction,
};
pub use halbarad_shell::{ShellConfig, TerminalShell};
