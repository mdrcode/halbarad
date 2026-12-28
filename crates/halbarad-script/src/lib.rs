//! Luau scripting host and its engine/action boundary.
//!
//! v1 is one Luau VM per `ScriptHost`. The host owns all triggers, aliases,
//! and timers and tracks loaded canonical paths. Loading is manual and
//! load-only.

mod engine;
mod error;
pub(crate) mod host;
mod line;
mod mutation_api;
mod outcome;
mod packages;
mod rule;
mod script_lifecycle;

pub use engine::{
    ConfigLoadEffect, ConfigLoadOrigin, ConfigLoadOutcome, ConfigPreparationInput,
    PreparedConfigLoad, ScriptedEngine,
};
pub use error::{BoxError, Result};
pub use host::{GlobalSnapshot, ScriptSummary};
pub use outcome::ScriptLoadOutcome;
pub use packages::{
    LoadedScript, PackageApplyResult, PackageHint, PackageLoadState, PackageOperation,
    PackageOutcome, PackagePreparationInput, PackageRollbackInput, PreparedPackageOperation,
    PreparedPackageRollback, lifecycle_notice,
};
pub use script_lifecycle::{PreparedScriptOperation, ScriptOperation, ScriptPreparationInput};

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
