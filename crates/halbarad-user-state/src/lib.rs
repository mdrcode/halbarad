//! Durable user state for Halbarad.
//!
//! This crate owns the user-state SQLite database, its SeaORM models and
//! migrations, and context-keyed access to input history and persistent
//! globals. Diagnostics, replay journals, play logs, and user-edited config
//! files belong to separate stores.

mod context;
mod input;
mod model;
mod runtime;
mod state;
mod time;

pub use context::ContextTracker;
#[cfg(feature = "test-support")]
pub use input::StoredSubmittedLine;
pub use input::{HistoryEntry, SubmittedLineExpansion, SubmittedLineFragment};
pub use model::context::UserContext;
pub use runtime::{RecordError, SubmittedLine, UserStateHandle, UserStateService};
pub use state::{UserState, UserStateOptions};
pub(crate) use time::now_micros;
