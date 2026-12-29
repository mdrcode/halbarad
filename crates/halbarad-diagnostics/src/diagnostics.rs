use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use halbarad_protocol::{ProtocolJournal, ProtocolObservation, SessionEndDetail, SessionStart};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection};
use sea_orm_migration::MigratorTrait;
use tokio::runtime::Builder;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;
use uuid::Uuid;

use crate::config::{DiagnosticsOptions, database_path};
use crate::migration::Migrator;
use crate::retention;
use crate::util::now_micros;
use crate::writer::{self, Command, Queue, ReadyState, Shared};

/// Read-only diagnostics counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagnosticsStats {
    pub enabled: bool,
    pub ready: bool,
    pub failed: bool,
    pub disabled: bool,
    pub enqueued: u64,
    pub written: u64,
    pub dropped: u64,
    pub queued: usize,
}

/// Cheap cloneable diagnostics handle.
#[derive(Clone)]
pub struct Diagnostics {
    inner: Option<Arc<Queue>>,
}

const PRUNE_DELAY: Duration = Duration::from_secs(30);
const DIAGNOSTICS_TIMEOUT: Duration = Duration::from_secs(20);

impl Diagnostics {
    /// Open the database and wait for the worker to become ready.
    ///
    /// Prefer [`Diagnostics::start`] when startup must not block the caller.
    pub async fn open(config: DiagnosticsOptions) -> Result<Self> {
        let diagnostics = Self::start(config)?;
        diagnostics.wait_ready().await?;
        Ok(diagnostics)
    }

    /// Start the diagnostics worker without waiting for SQLite.
    ///
    /// Disabled configurations return a no-op handle. Journal commands are
    /// queued while the worker opens the database and applies migrations.
    pub fn start(config: DiagnosticsOptions) -> Result<Self> {
        if !config.enabled {
            return Ok(Self { inner: None });
        }
        let (tx, rx) = mpsc::channel(config.max_queue_events.max(1));
        let shared = Arc::new(Shared {
            db: Mutex::new(None),
            queued_commands: AtomicUsize::new(0),
            enqueued: AtomicU64::new(0),
            written: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            disabled: AtomicBool::new(false),
            ready: watch::channel(ReadyState::Pending).0,
            done: watch::channel(false).0,
        });
        let queue = Arc::new(Queue {
            tx,
            shared: shared.clone(),
        });
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("halbarad-diagnostics".to_owned())
            .spawn(move || run_worker(config, rx, worker))
            .context("spawn diagnostics worker")?;
        Ok(Self { inner: Some(queue) })
    }

    /// Protocol journal adapter when journaling is enabled.
    ///
    /// Returns `None` for disabled diagnostics so connections can skip protocol
    /// observation construction entirely.
    pub fn protocol_journal(&self) -> Option<Arc<dyn ProtocolJournal>> {
        self.is_enabled()
            .then(|| Arc::new(self.clone()) as Arc<dyn ProtocolJournal>)
    }

    async fn wait_ready(&self) -> Result<()> {
        let Some(queue) = &self.inner else {
            return Ok(());
        };
        let mut ready = queue.shared.ready.subscribe();
        loop {
            match &*ready.borrow() {
                ReadyState::Ready => return Ok(()),
                ReadyState::Failed(error) => return Err(anyhow!(error.to_string())),
                ReadyState::Pending => {}
            }
            if ready.changed().await.is_err() {
                return Err(anyhow!("diagnostics worker stopped"));
            }
        }
    }

    /// SeaORM connection for direct entity queries, once the worker is ready.
    pub fn db(&self) -> Option<DatabaseConnection> {
        self.inner
            .as_ref()
            .and_then(|queue| queue.shared.db.lock().unwrap().clone())
    }

    pub fn is_enabled(&self) -> bool {
        self.inner.is_some()
    }

    pub fn is_ready(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(|queue| matches!(&*queue.shared.ready.borrow(), ReadyState::Ready))
    }

    pub fn stats(&self) -> DiagnosticsStats {
        let Some(queue) = &self.inner else {
            return DiagnosticsStats::default();
        };
        let ready = queue.shared.ready.borrow();
        DiagnosticsStats {
            enabled: true,
            ready: matches!(&*ready, ReadyState::Ready),
            failed: matches!(&*ready, ReadyState::Failed(_)),
            disabled: queue.shared.disabled.load(Ordering::Relaxed),
            enqueued: queue.shared.enqueued.load(Ordering::Relaxed),
            written: queue.shared.written.load(Ordering::Relaxed),
            dropped: queue.shared.dropped.load(Ordering::Relaxed),
            queued: queue.shared.queued_commands.load(Ordering::Relaxed),
        }
    }

    pub fn is_disabled(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(|queue| queue.shared.disabled.load(Ordering::Relaxed))
    }

    /// Wait until the worker has processed all commands queued so far.
    ///
    /// This is bounded so a stuck worker cannot hang the caller forever.
    pub async fn flush(&self) {
        let Some(queue) = &self.inner else {
            return;
        };
        let (ack, wait) = oneshot::channel();
        let result = timeout(DIAGNOSTICS_TIMEOUT, async {
            queue
                .tx
                .send(Command::Flush { ack: Some(ack) })
                .await
                .map_err(|error| error.to_string())?;
            wait.await.map_err(|error| error.to_string())?;
            Ok::<(), String>(())
        })
        .await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::error!(%error, "diagnostics flush failed"),
            Err(_) => {
                tracing::error!(
                    timeout = ?DIAGNOSTICS_TIMEOUT,
                    "diagnostics flush timed out"
                );
            }
        }
    }

    /// Drain queued writes and close the worker.
    ///
    /// This is bounded so a stuck worker cannot hang shutdown forever.
    pub async fn shutdown(&self) {
        let Some(queue) = &self.inner else {
            return;
        };
        let mut done = queue.shared.done.subscribe();
        if *done.borrow() {
            return;
        }
        let result = timeout(DIAGNOSTICS_TIMEOUT, async {
            if queue.tx.send(Command::Shutdown).await.is_err() && !*done.borrow() {
                return Err("diagnostics worker stopped".to_owned());
            }
            loop {
                if *done.borrow() {
                    return Ok::<(), String>(());
                }
                if done.changed().await.is_err() {
                    return Err("diagnostics worker stopped".to_owned());
                }
            }
        })
        .await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::error!(%error, "diagnostics shutdown failed"),
            Err(_) => {
                tracing::error!(
                    timeout = ?DIAGNOSTICS_TIMEOUT,
                    "diagnostics shutdown timed out"
                );
            }
        }
    }

    /// Run retention now. Useful for tests and manual maintenance.
    pub async fn prune_now(&self, config: &DiagnosticsOptions) -> Result<()> {
        self.wait_ready().await?;
        let Some(db) = self.db() else {
            return Ok(());
        };
        retention::prune(&db, config.retention_max_age, config.retention_max_sessions).await
    }
}

impl ProtocolJournal for Diagnostics {
    fn start_session(&self, start: SessionStart) -> Option<String> {
        let queue = self.inner.as_ref()?;
        let id = Uuid::now_v7().to_string();
        let command = Command::Start {
            uuid: id.clone(),
            start,
            started_at_micros: now_micros(),
        };
        queue.enqueue(command).then_some(id)
    }

    fn record(&self, session_id: &str, observation: ProtocolObservation) {
        let Some(queue) = self.inner.as_ref() else {
            return;
        };
        queue.enqueue(Command::Observation {
            session_uuid: session_id.to_owned(),
            observation,
            recorded_at_micros: now_micros(),
        });
    }

    fn end_session(&self, session_id: &str, detail: SessionEndDetail) {
        let Some(queue) = self.inner.as_ref() else {
            return;
        };
        queue.enqueue(Command::End {
            session_uuid: session_id.to_owned(),
            detail,
            ended_at_micros: now_micros(),
        });
    }
}

fn run_worker(config: DiagnosticsOptions, rx: mpsc::Receiver<Command>, shared: Arc<Shared>) {
    let runtime = match Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            shared.mark_failed(format!("create diagnostics runtime: {error}"));
            shared.finish();
            return;
        }
    };
    runtime.block_on(async move {
        let db = match open_database(&config).await {
            Ok(db) => db,
            Err(error) => {
                shared.mark_failed(format!("open diagnostics database: {error:#}"));
                shared.finish();
                return;
            }
        };
        *shared.db.lock().unwrap() = Some(db.clone());

        if let Err(error) = retention::reap_open_sessions(&db).await {
            tracing::error!(error = %error, "diagnostics open-session reap failed");
        }

        if config.prune_on_startup {
            let db = db.clone();
            let max_age = config.retention_max_age;
            let max_sessions = config.retention_max_sessions;
            tokio::spawn(async move {
                tokio::time::sleep(PRUNE_DELAY).await;
                if let Err(error) = retention::prune(&db, max_age, max_sessions).await {
                    tracing::error!(error = %error, "diagnostics prune failed");
                }
            });
        }

        shared.mark_ready();
        writer::run(db, rx, shared.clone()).await;
    });
}

async fn open_database(config: &DiagnosticsOptions) -> Result<DatabaseConnection> {
    prepare_storage(&config.database_url)?;
    let mut options = ConnectOptions::new(config.database_url.clone());
    options.max_connections(1);
    let db = Database::connect(options)
        .await
        .with_context(|| format!("connect {}", config.database_url))?;
    configure_db(&db).await?;
    Migrator::up(&db, None).await?;
    Ok(db)
}

async fn configure_db(db: &DatabaseConnection) -> Result<()> {
    // SQLite's default is UTF-8, but set it explicitly before any tables exist.
    db.execute_unprepared("PRAGMA encoding = 'UTF-8'").await?;
    db.execute_unprepared("PRAGMA foreign_keys = ON").await?;
    db.execute_unprepared("PRAGMA busy_timeout = 5000").await?;
    db.execute_unprepared("PRAGMA journal_mode = WAL").await?;
    db.execute_unprepared("PRAGMA synchronous = NORMAL").await?;
    Ok(())
}

fn prepare_storage(url: &str) -> Result<()> {
    let Some(path) = database_path(url) else {
        return Ok(());
    };
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        halbarad_environment::create_private_dir_all(parent)
            .with_context(|| format!("create database directory {}", parent.display()))?;
    }
    halbarad_environment::create_private_file(&path)
        .with_context(|| format!("create database {}", path.display()))?;
    Ok(())
}
