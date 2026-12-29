//! Platform paths and directory environment for Halbarad.
//!
//! This crate is the only place that reads Halbarad environment variables or
//! uses the `directories` crate.
//!
//! Three persistent locations are resolved:
//!
//! - [`HalbaradDirectories::diagnostics_dir`]: disposable diagnostics data and
//!   diagnostic logs; safe to delete.
//! - [`HalbaradDirectories::home_dir`]: durable app home for preferences,
//!   profiles, and input history.
//! - [`HalbaradDirectories::logs_dir`]: player-readable MUD logs.

mod environment;
mod path;
mod sqlite;
mod storage;

pub use environment::HalbaradDirectories;
pub use path::expand_tilde;
pub use sqlite::SqliteStorage;
pub use storage::{create_private_dir_all, create_private_file, open_private_append};
