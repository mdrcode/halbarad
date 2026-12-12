//! Read-only access to stored diagnostics sessions.
//!
//! Replay tooling must not start the diagnostics writer, migrations, retention,
//! or prune paths. This module opens the existing SQLite file read-only and
//! exposes ordered sessions and events.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder,
    QuerySelect,
};

use crate::config::{self, DiagnosticsConfig};
use crate::entities::{protocol_logical, sessions};

/// Summary row for session selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    pub uuid: String,
    pub endpoint: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub end_reason: Option<String>,
    pub event_count: u64,
}

/// A stored session and its logical events in replay order.
#[derive(Clone, Debug)]
pub struct ReplaySession {
    pub session: sessions::Model,
    pub events: Vec<protocol_logical::Model>,
}

/// Read-only view of the diagnostics database.
pub struct SessionStore {
    db: DatabaseConnection,
}

impl SessionStore {
    /// Open the default database from `HALBARAD_STATE_DIR` or the platform state path.
    pub async fn open_default() -> Result<Self> {
        let config = DiagnosticsConfig::from_env();
        Self::open_read_only(&config.database_url).await
    }

    /// Open a file-backed SQLite database without writing or migrating it.
    ///
    /// `input` may be a filesystem path or a `sqlite://` URL. In-memory
    /// databases are rejected because there is nothing to replay.
    pub async fn open_read_only(input: &str) -> Result<Self> {
        let url = read_only_url(input)?;
        let db = sea_orm::Database::connect(&url)
            .await
            .with_context(|| format!("open diagnostics database read-only: {input}"))?;
        Ok(Self { db })
    }

    /// List recent sessions, newest first.
    pub async fn list_sessions(&self, limit: usize) -> Result<Vec<SessionSummary>> {
        let sessions = sessions::Entity::find()
            .order_by_desc(sessions::Column::StartedAt)
            .limit(limit as u64)
            .all(&self.db)
            .await?;
        let mut summaries = Vec::with_capacity(sessions.len());
        for session in sessions {
            let event_count = protocol_logical::Entity::find()
                .filter(protocol_logical::Column::SessionId.eq(session.id))
                .count(&self.db)
                .await?;
            summaries.push(SessionSummary {
                uuid: session.uuid,
                endpoint: session.endpoint,
                started_at: session.started_at,
                ended_at: session.ended_at,
                end_reason: session.end_reason,
                event_count,
            });
        }
        Ok(summaries)
    }

    /// Load one session and its events by exact UUID.
    pub async fn load_session(&self, uuid: &str) -> Result<Option<ReplaySession>> {
        let Some(session) = sessions::Entity::find()
            .filter(sessions::Column::Uuid.eq(uuid))
            .one(&self.db)
            .await?
        else {
            return Ok(None);
        };
        let events = protocol_logical::Entity::find()
            .filter(protocol_logical::Column::SessionId.eq(session.id))
            .order_by_asc(protocol_logical::Column::Seq)
            .all(&self.db)
            .await?;
        Ok(Some(ReplaySession { session, events }))
    }
}

fn read_only_url(input: &str) -> Result<String> {
    let path = if input.starts_with("sqlite:") {
        config::database_path(input).context("replay requires a file-backed SQLite database")?
    } else {
        PathBuf::from(input)
    };
    if path.as_os_str().is_empty() {
        bail!("replay requires a file-backed SQLite database");
    }
    Ok(format!("sqlite://{}?mode=ro", path.display()))
}
