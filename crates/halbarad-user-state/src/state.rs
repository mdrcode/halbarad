use std::path::Path;

use anyhow::{Context, Result};
use halbarad_environment::SqliteStorage;
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection};
use sea_orm_migration::MigratorTrait;

#[cfg(any(test, feature = "test-support"))]
use crate::input::StoredSubmittedLine;
use crate::input::{self, HistoryEntry, SubmittedLineFragment};
use crate::model::context::UserContext;
use crate::model::migration::Migrator;

const DATABASE_FILE: &str = "halbarad.db";

/// Connection configuration for the durable user-state database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserStateOptions {
    pub storage: SqliteStorage,
}

impl UserStateOptions {
    pub fn from_directory(directory: impl AsRef<Path>) -> Self {
        Self {
            storage: SqliteStorage::File(directory.as_ref().join(DATABASE_FILE)),
        }
    }

    pub fn in_memory() -> Self {
        Self {
            storage: SqliteStorage::InMemory,
        }
    }

    pub fn disabled() -> Self {
        Self {
            storage: SqliteStorage::Disabled,
        }
    }
}

/// Durable user-state facade.
pub struct UserState {
    db: DatabaseConnection,
}

impl UserState {
    /// Open a database connection and apply pending migrations.
    pub async fn open(config: UserStateOptions) -> Result<Self> {
        let db = open_connection(&config).await?;
        Migrator::up(&db, None).await?;
        Ok(Self { db })
    }

    /// Open an additional connection without applying migrations.
    ///
    /// The runtime persistence service uses one owned connection; this is
    /// available for tools and tests that need an independent connection.
    pub async fn open_reader(config: UserStateOptions) -> Result<Self> {
        let db = open_connection(&config).await?;
        Ok(Self { db })
    }

    /// Record one raw input line with its fragments and flushed expansions.
    pub async fn record_submitted_line(
        &self,
        context: &UserContext,
        raw_input: &str,
        recalled_history: bool,
        repeat_count: u32,
        fragments: &[SubmittedLineFragment],
    ) -> Result<()> {
        input::operations::record_submitted_line(
            &self.db,
            context,
            raw_input,
            recalled_history,
            repeat_count,
            fragments,
        )
        .await
    }

    /// Return newest-first raw history for a context.
    pub async fn recent_raw_history(
        &self,
        context: &UserContext,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>> {
        input::operations::recent_raw_history(&self.db, context, limit).await
    }

    /// Return newest-first submissions with ordered fragments and expansions.
    ///
    /// Available only to tests via the `test-support` feature.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn stored_submitted_lines(
        &self,
        context: &UserContext,
        limit: usize,
    ) -> Result<Vec<StoredSubmittedLine>> {
        input::operations::stored_submitted_lines(&self.db, context, limit).await
    }
}

async fn open_connection(config: &UserStateOptions) -> Result<DatabaseConnection> {
    let database_url = config
        .storage
        .read_write_url()
        .context("user-state storage is disabled")?;
    config
        .storage
        .prepare_storage()
        .context("prepare user-state storage")?;
    let mut options = ConnectOptions::new(database_url.clone());
    options.max_connections(1);
    let db = Database::connect(options)
        .await
        .with_context(|| format!("connect {database_url}"))?;
    configure_db(&db).await?;
    Ok(db)
}

async fn configure_db(db: &DatabaseConnection) -> Result<()> {
    db.execute_unprepared("PRAGMA encoding = 'UTF-8'").await?;
    db.execute_unprepared("PRAGMA foreign_keys = ON").await?;
    db.execute_unprepared("PRAGMA busy_timeout = 5000").await?;
    db.execute_unprepared("PRAGMA journal_mode = WAL").await?;
    db.execute_unprepared("PRAGMA synchronous = FULL").await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::SubmittedLineExpansion;
    use crate::model::context::UserContext;

    fn expansion(text: &str) -> SubmittedLineExpansion {
        SubmittedLineExpansion {
            expanded_input: text.to_owned(),
        }
    }

    fn fragment(text: &str, repeat_count: u32, expansions: &[&str]) -> SubmittedLineFragment {
        SubmittedLineFragment {
            fragment: text.to_owned(),
            repeat_count,
            expansions: expansions.iter().copied().map(expansion).collect(),
        }
    }

    fn raw_inputs(entries: Vec<HistoryEntry>) -> Vec<String> {
        entries.into_iter().map(|entry| entry.raw_input).collect()
    }

    #[tokio::test]
    async fn file_database_persists_across_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let config = UserStateOptions::from_directory(directory.path());
        let context = UserContext::endpoint_only("mume.org:4242").with_character("Helfric");
        let fragments = vec![fragment("look", 1, &["look"])];

        {
            let store = UserState::open(config.clone()).await.unwrap();
            store
                .record_submitted_line(&context, "look", true, 1, &fragments)
                .await
                .unwrap();
        }

        let store = UserState::open(config).await.unwrap();
        assert_eq!(
            raw_inputs(store.recent_raw_history(&context, 10).await.unwrap()),
            ["look"]
        );
        assert_eq!(
            store.stored_submitted_lines(&context, 10).await.unwrap()[0].fragments,
            fragments
        );
    }
}
