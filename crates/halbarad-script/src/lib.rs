//! Luau scripting host and its engine/action boundary.
//!
//! v1 is one Luau VM per `ScriptHost`. The host owns all triggers, aliases,
//! and timers and tracks loaded canonical paths. Loading is manual and
//! load-only.

mod engine;
mod error;
mod events;
pub(crate) mod host;
mod line;
mod mutation_api;
mod outcome;
mod packages;
mod rule;

pub use engine::{ConfigPreparationInput, PreparedConfigLoad, ScriptedEngine};
pub use error::{BoxError, Result};
pub(crate) use events::{ScriptAction, ScriptEvent};
pub use host::{GlobalSnapshot, ScriptSummary};
pub use outcome::ScriptLoadOutcome;
pub use packages::{
    PackageOperation, PackagePreparationInput, PreparedPackageOperation, lifecycle_notice,
};
