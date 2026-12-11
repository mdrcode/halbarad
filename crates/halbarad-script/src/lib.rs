//! Luau scripting host and its engine/action boundary.
//!
//! v1 is one Luau VM per `ScriptHost`. A `ScriptUnit` is one loaded file that
//! owns the rules and timers it registered. Loading is manual and load-only.

mod engine;
mod host;
mod rule;
mod value;

pub use engine::ScriptedEngine;
pub use host::{ScriptHost, ScriptLoadError, ScriptUnit};
pub use rule::{MatcherKind, RuleSpec};
pub use value::ScriptValue;

/// Stable identity for one server line or prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OutputId(pub u64);

/// Input to the script host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptEvent {
    Line {
        id: OutputId,
        raw: String,
        plain: String,
    },
    Prompt {
        id: OutputId,
        raw: String,
        plain: String,
    },
    Input(String),
    Tick(u64),
    Gmcp {
        module: String,
        payload: String,
    },
}

/// Output from the script host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptAction {
    Print(String),
    Suppress(OutputId),
    Replace { id: OutputId, text: String },
    SendInput(String),
    InjectInput(String),
    SendGmcp(String),
    Error(String),
}
