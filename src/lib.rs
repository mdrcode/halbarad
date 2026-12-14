//! Halbarad client library.
//!
//! The shell and demo transport live here. Connection ports and adapters live in
//! `halbarad-connection`; the engine is implemented by `halbarad-engine`; input
//! state lives in `halbarad-input`; terminal plumbing lives in `halbarad-renderer`.

pub mod config;
pub mod demo;
pub mod replay;

pub use demo::InMemoryConnection;
pub use halbarad_command::{COMMANDS, Command, CommandOwner, CommandSpec};
pub use halbarad_connection::{
    ConnectionEvent, MudConnection, ProtocolEmitter, ServerLine, ServerPrompt, StatusEvent,
    TelnetConnection, TerminalSize,
};
pub use halbarad_engine::{EchoMode, EngineAction, EngineEvent, MudEngine, SessionEngine};
pub use halbarad_script::ScriptedEngine;
pub use halbarad_shell::{
    Notice, NoticeLevel, PromptEchoPolicy, ShellAction, ShellConfig, ShellInput, TerminalShell,
};
