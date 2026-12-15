//! Durable user state for Halbarad.
//!
//! This crate owns the user-state SQLite database, its SeaORM models and
//! migrations, and context-keyed access to input history and persistent
//! globals. Diagnostics, replay journals, MUD logs, and user-edited config
//! files belong to separate stores.

use std::time::{SystemTime, UNIX_EPOCH};

mod input;
mod model;
mod state;

pub use input::{HistoryEntry, InputExpansion, InputFragment, SubmissionWithExpansions};
pub use model::context::UserContext;
pub use model::input::{input_expansions, input_fragments, input_history};
pub use model::migration::Migrator;
pub use state::{UserState, UserStateConfig};

fn now_micros() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_micros()).ok())
        .unwrap_or(0)
}
