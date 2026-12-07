//! Halbarad client library.
//!
//! The shell and demo transport live here. Connection ports and adapters live in
//! `halbarad-connection`; the engine is implemented by `halbarad-engine`; input
//! state lives in `halbarad-input`; terminal plumbing lives in `halbarad-renderer`.

pub mod demo;

pub use demo::{DemoEngine, InMemoryConnection};
pub use halbarad_connection::{
    ConnectionEvent, MudConnection, Prompt, PromptLine, TelnetConnection, TerminalSize,
};
pub use halbarad_engine::{
    EchoMode, EngineEvent, MudEngine, PromptEchoPolicy, SessionEngine, ShellAction, StatusEvent,
};
pub use halbarad_shell::{ShellConfig, TerminalShell};
