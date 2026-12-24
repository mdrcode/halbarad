//! Luau scripting host and its engine/action boundary.
//!
//! v1 is one Luau VM per `ScriptHost`. The host owns all triggers, aliases,
//! and timers and tracks loaded canonical paths. Loading is manual and
//! load-only.

mod engine;
mod host;
mod line;
mod mutation_api;
mod rule;

pub use engine::{ScriptLoadOutcome, ScriptedEngine};
pub(crate) use host::ScriptHost;
pub use host::{GlobalSnapshot, ScriptSummary};

/// Input to the script host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ScriptEvent {
    Line(String),
    Prompt(String),
    Tick(u64),
    Gmcp {
        module: String,
        payload: String,
        json: Option<serde_json::Value>,
    },
    GmcpReady,
    GmcpDisabled,
}

/// Output from the script host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ScriptAction {
    Print(String),
    SendInput(String),
    SendGmcp(String),
    Notify { title: Option<String>, body: String },
    Error(String),
    ReplaceHints(Vec<halbarad_engine::CompletionHint>),
}
