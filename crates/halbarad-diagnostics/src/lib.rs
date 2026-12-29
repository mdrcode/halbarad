//! Local diagnostics for Halbarad.
//!
//! The first slice stores logical protocol events in SQLite through SeaORM.
//! Connections record normalized observations through `halbarad_protocol::ProtocolJournal`;
//! this crate owns the queue, writer, migrations, retention, and SeaORM facade.

mod config;
mod diagnostics;
mod entities;
mod migration;
mod read;
mod retention;
mod util;
mod writer;

pub use config::{DiagnosticsConfig, QueueConfig, RetentionConfig};
pub use diagnostics::{Diagnostics, DiagnosticsStats};
pub use entities::{protocol_logical, sessions};
pub use read::{ReplaySession, SessionStore, SessionSummary};

#[cfg(test)]
mod tests;
