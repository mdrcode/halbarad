//! Luau scripting host and its engine/action boundary.
//!
//! v1 is one Luau VM per `ScriptHost`. The host owns all triggers, aliases,
//! and timers and tracks loaded canonical paths. Loading is manual and
//! load-only.

mod engine;
pub(crate) mod host;
mod line;
mod mutation_api;
mod outcome;
mod packages;
mod rule;

pub use engine::{ConfigLoadEffect, ConfigLoadOutcome, ScriptedEngine};
pub use host::{GlobalSnapshot, ScriptSummary};
pub use outcome::{AppliedScript, ScriptChange, ScriptChangeOutcome, ScriptLoadOutcome};
pub use packages::{
    LoadedScript, PackageJobResult, PackageLoadState, PackageOperation, lifecycle_notice,
};

/// Input to the script host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ScriptEvent {
    Prompt(String),
    Tick(u64),
    Gmcp {
        module: String,
        payload: String,
        json: Option<serde_json::Value>,
    },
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
    SetCharacter(String),
    ClearCharacter,
}
