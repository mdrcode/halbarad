//! Halbarad client library.
//!
//! The shell and demo transport live here. Connection ports and adapters live in
//! `halbarad-connection`; the engine is implemented by `halbarad-engine`; input
//! state lives in `halbarad-input`; terminal plumbing lives in `halbarad-renderer`.

pub mod demo;
pub mod replay;

pub use demo::{DemoEngine, InMemoryConnection};
pub use halbarad_connection::{
    ConnectionEvent, MudConnection, ProtocolEmitter, ServerLine, ServerPrompt, TelnetConnection,
    TerminalSize,
};
pub use halbarad_engine::{
    EchoMode, EngineEvent, LOCAL_COMMANDS, LocalCommand, LocalCommandSpec, MudEngine,
    PromptEchoPolicy, SessionEngine, ShellAction, StatusEvent, local_command_help,
    local_command_names,
};
pub use halbarad_script::{
    ScriptAction, ScriptEvent, ScriptHost, ScriptedEngine, script_command_help,
    script_command_names,
};
pub use halbarad_shell::{ShellConfig, TerminalShell};
