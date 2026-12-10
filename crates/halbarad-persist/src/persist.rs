use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize};

use anyhow::{Context, Result};
use halbarad_connection::{ProtocolEvent, ProtocolSink, SessionEndReason, SessionStart};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection};
use sea_orm_migration::MigratorTrait;
use tokio::sync::{Notify, mpsc};
use uuid::Uuid;

use crate::config::{PersistConfig, database_path};
use crate::migration::Migrator;
use crate::retention;
use crate::writer::{self, Command, Shared};

/// Cheap cloneable persistence handle.
#[derive(Clone)]
pub struct Persist {
    inner: Option<Arc<Shared>>,
}

impl Persist {
    /// Open the database and start the background writer.
    ///
    /// Disabled configurations return a no-op handle. Database failures are
    /// returned to the caller so it can decide whether to continue without
    /// persistence.
    pub async fn open(config: PersistConfig) -> Result<Self> {
        if !config.is_capturing() {
            return Ok(Self { inner: None });
        }
        ensure_parent(&config.database_url)?;
        let mut options = ConnectOptions::new(config.database_url.clone());
        options.max_connections(1);
        let db = Database::connect(options)
            .await
            .with_context(|| format!("connect {}", config.database_url))?;
        configure_db(&db).await?;
        Migrator::up(&db, None).await?;
        secure_database(&config.database_url);

        let capture = serde_json::json!({
            "protocol_logical": config.capture.protocol_logical,
            "protocol_raw": config.capture.protocol_raw,
        })
        .to_string();
        let (tx, rx) = mpsc::channel(config.queue.max_events.max(1));
        let shared = Arc::new(Shared {
            db: db.clone(),
            tx,
            queued_bytes: AtomicUsize::new(0),
            disabled: AtomicBool::new(false),
            done: Notify::new(),
            queue: config.queue.clone(),
            capture,
        });
        tokio::spawn(writer::run(db.clone(), rx, shared.clone()));

        if config.retention.prune_on_startup {
            let retention = config.retention.clone();
            tokio::spawn(async move {
                if let Err(error) = retention::prune(&db, &retention).await {
                    tracing::error!(error = %error, "persistence prune failed");
                }
            });
        }

        Ok(Self {
            inner: Some(shared),
        })
    }

    /// SeaORM connection for direct entity queries.
    pub fn db(&self) -> Option<DatabaseConnection> {
        self.inner.as_ref().map(|inner| inner.db.clone())
    }

    pub fn is_enabled(&self) -> bool {
        self.inner.is_some()
    }

    pub fn is_disabled(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(|inner| inner.disabled.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// Drain queued writes and close the writer.
    pub async fn shutdown(&self) {
        let Some(inner) = &self.inner else {
            return;
        };
        if inner.tx.is_closed() {
            return;
        }
        let _ = inner.tx.send(Command::Shutdown).await;
        inner.done.notified().await;
    }

    /// Run retention now. Useful for tests and manual maintenance.
    pub async fn prune_now(&self, config: &crate::RetentionConfig) -> Result<()> {
        let Some(inner) = &self.inner else {
            return Ok(());
        };
        retention::prune(&inner.db, config).await
    }
}

impl ProtocolSink for Persist {
    fn start_session(&self, start: SessionStart) -> Option<String> {
        let inner = self.inner.as_ref()?;
        let id = Uuid::now_v7().to_string();
        let command = Command::Start {
            uuid: id.clone(),
            start,
            capture: inner.capture.clone(),
        };
        inner.enqueue(command).then_some(id)
    }

    fn record(&self, session_id: &str, event: ProtocolEvent) {
        let Some(inner) = self.inner.as_ref() else {
            return;
        };
        inner.enqueue(Command::Event {
            session_uuid: session_id.to_owned(),
            event,
        });
    }

    fn end_session(&self, session_id: &str, reason: SessionEndReason) {
        let Some(inner) = self.inner.as_ref() else {
            return;
        };
        inner.enqueue(Command::End {
            session_uuid: session_id.to_owned(),
            reason,
        });
    }
}

async fn configure_db(db: &DatabaseConnection) -> Result<()> {
    // SQLite's default is UTF-8, but set it explicitly before any tables exist.
    db.execute_unprepared("PRAGMA encoding = 'UTF-8'").await?;
    db.execute_unprepared("PRAGMA foreign_keys = ON").await?;
    db.execute_unprepared("PRAGMA busy_timeout = 5000").await?;
    db.execute_unprepared("PRAGMA journal_mode = WAL").await?;
    db.execute_unprepared("PRAGMA synchronous = NORMAL").await?;
    db.execute_unprepared("PRAGMA auto_vacuum = INCREMENTAL")
        .await?;
    Ok(())
}

fn ensure_parent(url: &str) -> Result<()> {
    let Some(path) = database_path(url) else {
        return Ok(());
    };
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    let existed = parent.exists();
    std::fs::create_dir_all(parent)
        .with_context(|| format!("create data directory {}", parent.display()))?;
    if !existed {
        secure_dir(parent);
    }
    Ok(())
}

fn secure_database(url: &str) {
    let Some(path) = database_path(url) else {
        return;
    };
    secure_file(&path);
    secure_file(&std::path::PathBuf::from(format!("{}-wal", path.display())));
    secure_file(&std::path::PathBuf::from(format!("{}-shm", path.display())));
}

#[cfg(unix)]
fn secure_dir(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn secure_dir(_path: &Path) {}

#[cfg(unix)]
fn secure_file(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn secure_file(_path: &Path) {}
