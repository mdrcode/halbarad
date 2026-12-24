use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use halbarad_environment::{HalbaradEnvironment, create_private_dir_all, create_private_file};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection};
use sea_orm_migration::MigratorTrait;

#[cfg(any(test, feature = "test-support"))]
use crate::input::StoredSubmittedLine;
use crate::input::{
    self, DEFAULT_MAX_EXPANSIONS_PER_SUBMISSION, DEFAULT_MAX_LINE_BYTES, HistoryEntry, InputLimits,
    SubmittedLineFragment,
};
use crate::model::context::UserContext;
use crate::model::migration::Migrator;

/// Connection and write-safeguard configuration for the durable user-state database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserStateConfig {
    pub database_url: String,
    pub max_expansions_per_submission: usize,
    pub max_line_bytes: usize,
}

impl UserStateConfig {
    /// Resolve the database path under the resolved app home directory.
    pub fn from_env() -> Result<Self> {
        let environment = HalbaradEnvironment::from_env();
        let home = environment
            .directories
            .home_dir()
            .context("user home directory is unavailable")?;
        Ok(Self::from_path(home.join("halbarad.db")))
    }

    pub fn from_path(path: impl AsRef<Path>) -> Self {
        Self {
            database_url: database_url_for_path(path.as_ref()),
            max_expansions_per_submission: DEFAULT_MAX_EXPANSIONS_PER_SUBMISSION,
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
        }
    }

    pub fn in_memory() -> Self {
        Self {
            database_url: "sqlite::memory:".to_owned(),
            max_expansions_per_submission: DEFAULT_MAX_EXPANSIONS_PER_SUBMISSION,
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
        }
    }
}

/// Durable user-state facade.
pub struct UserState {
    db: DatabaseConnection,
    limits: InputLimits,
}

impl UserState {
    /// Open a database connection and apply pending migrations.
    pub async fn open(config: UserStateConfig) -> Result<Self> {
        let db = open_connection(&config).await?;
        Migrator::up(&db, None).await?;
        Ok(Self {
            db,
            limits: input_limits(&config),
        })
    }

    /// Open an additional connection without applying migrations.
    ///
    /// The runtime persistence service uses one owned connection; this is
    /// available for tools and tests that need an independent connection.
    pub async fn open_reader(config: UserStateConfig) -> Result<Self> {
        let db = open_connection(&config).await?;
        Ok(Self {
            db,
            limits: input_limits(&config),
        })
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
            self.limits,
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

fn input_limits(config: &UserStateConfig) -> InputLimits {
    InputLimits {
        max_expansions_per_submission: config.max_expansions_per_submission,
        max_line_bytes: config.max_line_bytes,
    }
}

async fn open_connection(config: &UserStateConfig) -> Result<DatabaseConnection> {
    prepare_storage(&config.database_url)?;
    let mut options = ConnectOptions::new(config.database_url.clone());
    options.max_connections(1);
    let db = Database::connect(options)
        .await
        .with_context(|| format!("connect {}", config.database_url))?;
    configure_db(&db).await?;
    Ok(db)
}

fn database_url_for_path(path: &Path) -> String {
    format!("sqlite://{}?mode=rwc", path.display())
}

fn database_path(url: &str) -> Option<PathBuf> {
    let path = url.strip_prefix("sqlite://")?;
    let path = path.split('?').next().unwrap_or(path);
    if path.is_empty() || path == ":memory:" {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

fn prepare_storage(url: &str) -> Result<()> {
    let Some(path) = database_path(url) else {
        return Ok(());
    };
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        create_private_dir_all(parent)
            .with_context(|| format!("create user-state directory {}", parent.display()))?;
    }
    create_private_file(&path)
        .with_context(|| format!("create user-state database {}", path.display()))?;
    Ok(())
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

    #[test]
    fn default_expansion_cap_is_128() {
        assert_eq!(
            UserStateConfig::in_memory().max_expansions_per_submission,
            128
        );
    }

    #[tokio::test]
    async fn file_database_persists_across_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let config = UserStateConfig::from_path(directory.path().join("halbarad.db"));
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
