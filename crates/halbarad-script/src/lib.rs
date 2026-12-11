//! Luau scripting host and its engine/action boundary.
//!
//! v1 is one Luau VM per `ScriptHost`. The host owns all triggers, aliases,
//! and timers and tracks loaded canonical paths. Loading is manual and
//! load-only.

mod command;
mod engine;
mod host;
mod rule;

pub use command::{script_command_help, script_command_names};
pub use engine::ScriptedEngine;
pub use host::ScriptHost;

/// Input to the script host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptEvent {
    Line(String),
    Prompt(String),
    Tick(u64),
    Gmcp { module: String, payload: String },
}

/// Output from the script host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptAction {
    Print(String),
    SendInput(String),
    InjectInput(String),
    SendGmcp(String),
}
