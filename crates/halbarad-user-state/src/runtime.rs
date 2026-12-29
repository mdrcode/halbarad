use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::{SubmittedLineFragment, UserContext, UserState, UserStateConfig};

const HISTORY_RECALL_LIMIT: usize = 10_000;
const COMMAND_QUEUE_CAPACITY: usize = 64;
// Longer than SQLite's 5s busy_timeout so an in-flight write can finish.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(6);
const READ_WARNING: &str =
    "input history could not be loaded; history may be missing (see diagnostics log)";
const WRITE_WARNING: &str =
    "input history persistence failed; recent input may not be saved (see diagnostics log)";
const STARTUP_WARNING: &str = "input history persistence disabled (see diagnostics log)";

/// Why a submission could not be queued for persistence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordError {
    QueueFull,
    ServiceClosed,
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QueueFull => f.write_str("user-state command queue is full"),
            Self::ServiceClosed => f.write_str("user-state service is unavailable"),
        }
    }
}

impl std::error::Error for RecordError {}

/// One completed submitted line queued for persistence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmittedLine {
    pub raw_input: String,
    pub recalled_history: bool,
    pub repeat_count: u32,
    pub fragments: Vec<SubmittedLineFragment>,
}

enum UserStateCommand {
    Record {
        context: UserContext,
        submitted_line: SubmittedLine,
    },
    LoadHistory {
        context: UserContext,
        reply: oneshot::Sender<anyhow::Result<Vec<String>>>,
    },
    Shutdown,
}

/// Clonable, fail-open runtime handle passed to context-aware components.
#[derive(Clone)]
pub struct UserStateHandle {
    sender: mpsc::Sender<UserStateCommand>,
    warning: Arc<Mutex<Option<String>>>,
}

impl UserStateHandle {
    pub fn record_submitted_line(
        &self,
        context: UserContext,
        submitted_line: SubmittedLine,
    ) -> Result<(), RecordError> {
        match self.sender.try_send(UserStateCommand::Record {
            context,
            submitted_line,
        }) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                set_warning(&self.warning, WRITE_WARNING);
                Err(RecordError::QueueFull)
            }
            Err(TrySendError::Closed(_)) => {
                set_warning(&self.warning, WRITE_WARNING);
                Err(RecordError::ServiceClosed)
            }
        }
    }

    /// Enqueue a history load synchronously and return the response future.
    ///
    /// Sending before returning establishes that the snapshot precedes any
    /// records enqueued later for the same context, so restored history is
    /// strictly older than the live session layer.
    pub fn start_history_load(
        &self,
        context: &UserContext,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<Vec<String>>> + Send + 'static>> {
        let (reply, response) = oneshot::channel();
        if let Err(error) = self.sender.try_send(UserStateCommand::LoadHistory {
            context: context.clone(),
            reply,
        }) {
            let message = match error {
                TrySendError::Full(_) => {
                    tracing::warn!("user-state command queue is full; history load skipped");
                    "user-state command queue is full"
                }
                TrySendError::Closed(_) => {
                    tracing::warn!("user-state service unavailable; history load skipped");
                    "user-state service unavailable"
                }
            };
            set_warning(&self.warning, READ_WARNING);
            let error = anyhow::anyhow!(message);
            return Box::pin(async move { Err(error) });
        }
        let warning = Arc::clone(&self.warning);
        Box::pin(async move {
            match response.await {
                Ok(result) => {
                    if result.is_err() {
                        set_warning(&warning, READ_WARNING);
                    }
                    result
                }
                Err(_) => {
                    tracing::warn!("user-state service stopped before answering history load");
                    set_warning(&warning, READ_WARNING);
                    Err(anyhow::anyhow!(
                        "user-state service stopped before answering history load"
                    ))
                }
            }
        })
    }

    #[cfg(test)]
    pub async fn load_history(&self, context: &UserContext) -> anyhow::Result<Vec<String>> {
        self.start_history_load(context).await
    }

    pub fn take_warning(&self) -> Option<String> {
        self.warning
            .lock()
            .ok()
            .and_then(|mut warning| warning.take())
    }
}

/// Owned guard around one background user-state service task.
pub struct UserStateService {
    handle: UserStateHandle,
    worker: JoinHandle<()>,
}

impl UserStateService {
    /// Spawn the service immediately; database open and migrations run on the
    /// background worker.
    pub fn spawn(config: UserStateConfig) -> Self {
        let (sender, receiver) = mpsc::channel(COMMAND_QUEUE_CAPACITY);
        let warning = Arc::new(Mutex::new(None));
        let worker_warning = Arc::clone(&warning);
        let worker = tokio::spawn(async move {
            open_and_serve(config, receiver, worker_warning).await;
        });
        Self {
            handle: UserStateHandle { sender, warning },
            worker,
        }
    }

    /// Spawn a service whose persistence is unavailable at startup.
    pub fn spawn_unavailable(error: impl Into<anyhow::Error>) -> Self {
        let (sender, _receiver) = mpsc::channel(COMMAND_QUEUE_CAPACITY);
        let warning = Arc::new(Mutex::new(None));
        let worker_warning = Arc::clone(&warning);
        let error = error.into();
        let worker = tokio::spawn(async move {
            report_startup_failure(error, &worker_warning);
        });
        Self {
            handle: UserStateHandle { sender, warning },
            worker,
        }
    }

    pub fn handle(&self) -> UserStateHandle {
        self.handle.clone()
    }

    pub async fn shutdown(self) {
        self.shutdown_with_timeout(SHUTDOWN_TIMEOUT).await;
    }

    async fn shutdown_with_timeout(self, timeout: Duration) {
        let Self { handle, mut worker } = self;
        let shutdown = async {
            let _ = handle.sender.send(UserStateCommand::Shutdown).await;
            (&mut worker).await
        };
        match tokio::time::timeout(timeout, shutdown).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "user-state worker task failed"),
            Err(_) => {
                tracing::warn!("user-state worker shutdown timed out; aborting task");
                worker.abort();
                match worker.await {
                    Ok(()) => {}
                    Err(error) if error.is_cancelled() => {}
                    Err(error) => {
                        tracing::warn!(%error, "user-state worker task failed during abort");
                    }
                }
            }
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl UserStateService {
    /// Test/library seam: spawn using an already-open store.
    pub fn spawn_with_store(store: Arc<UserState>) -> Self {
        Self::spawn_with_store_and_capacity(store, COMMAND_QUEUE_CAPACITY)
    }

    fn spawn_with_store_and_capacity(store: Arc<UserState>, capacity: usize) -> Self {
        let (sender, receiver) = mpsc::channel(capacity);
        let warning = Arc::new(Mutex::new(None));
        let worker_warning = Arc::clone(&warning);
        let worker = tokio::spawn(async move {
            service_loop(store, receiver, worker_warning).await;
        });
        Self {
            handle: UserStateHandle { sender, warning },
            worker,
        }
    }
}

fn set_warning(warning: &Mutex<Option<String>>, message: &str) {
    if let Ok(mut warning) = warning.lock()
        && warning.is_none()
    {
        *warning = Some(message.to_owned());
    }
}

fn report_startup_failure(error: anyhow::Error, warning: &Mutex<Option<String>>) {
    tracing::warn!(%error, "user-state persistence disabled");
    set_warning(warning, STARTUP_WARNING);
}

async fn open_and_serve(
    config: UserStateConfig,
    receiver: mpsc::Receiver<UserStateCommand>,
    warning: Arc<Mutex<Option<String>>>,
) {
    let store = match UserState::open(config).await {
        Ok(store) => Arc::new(store),
        Err(error) => {
            report_startup_failure(error, &warning);
            return;
        }
    };
    service_loop(store, receiver, warning).await;
}

async fn service_loop(
    store: Arc<UserState>,
    mut receiver: mpsc::Receiver<UserStateCommand>,
    warning: Arc<Mutex<Option<String>>>,
) {
    let mut consecutive_failures = 0usize;
    while let Some(command) = receiver.recv().await {
        match command {
            UserStateCommand::Record {
                context,
                submitted_line,
            } => {
                let result = store
                    .record_submitted_line(
                        &context,
                        &submitted_line.raw_input,
                        submitted_line.recalled_history,
                        submitted_line.repeat_count,
                        &submitted_line.fragments,
                    )
                    .await;
                match result {
                    Ok(()) => consecutive_failures = 0,
                    Err(error) => {
                        consecutive_failures += 1;
                        if consecutive_failures == 1 || consecutive_failures.is_multiple_of(100) {
                            tracing::warn!(
                                %error,
                                consecutive_failures,
                                "user-state record failed; skipping"
                            );
                        }
                        set_warning(&warning, WRITE_WARNING);
                    }
                }
            }
            UserStateCommand::LoadHistory { context, reply } => {
                if reply.is_closed() {
                    continue;
                }
                let result = store
                    .recent_raw_history(&context, HISTORY_RECALL_LIMIT)
                    .await
                    .map(|rows| rows.into_iter().rev().map(|row| row.raw_input).collect());
                if let Err(error) = &result {
                    tracing::warn!(%error, "user-state history load failed");
                }
                let _ = reply.send(result);
            }
            UserStateCommand::Shutdown => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SubmittedLineExpansion, UserContext};

    async fn in_memory_store() -> Arc<UserState> {
        Arc::new(
            UserState::open(UserStateConfig::in_memory())
                .await
                .expect("open in-memory user state"),
        )
    }

    fn record(raw_input: &str) -> SubmittedLine {
        SubmittedLine {
            raw_input: raw_input.to_owned(),
            recalled_history: false,
            repeat_count: 1,
            fragments: vec![],
        }
    }

    #[tokio::test]
    async fn service_persists_queued_submissions_and_shutdown_drains() {
        let store = in_memory_store().await;
        let service = UserStateService::spawn_with_store(Arc::clone(&store));
        let handle = service.handle();
        let context = UserContext::endpoint_only("mume.org:4242");
        handle
            .record_submitted_line(
                context.clone(),
                SubmittedLine {
                    raw_input: "look".to_owned(),
                    recalled_history: false,
                    repeat_count: 1,
                    fragments: vec![SubmittedLineFragment {
                        fragment: "look".to_owned(),
                        repeat_count: 1,
                        expansions: vec![SubmittedLineExpansion {
                            expanded_input: "look".to_owned(),
                        }],
                    }],
                },
            )
            .unwrap();
        service.shutdown().await;

        let rows = store.recent_raw_history(&context, 10).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].raw_input, "look");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn command_queue_full_drops_record_and_warns() {
        let store = in_memory_store().await;
        let service = UserStateService::spawn_with_store_and_capacity(Arc::clone(&store), 1);
        let handle = service.handle();
        let context = UserContext::endpoint_only("mume.org:4242");
        assert!(
            handle
                .record_submitted_line(context.clone(), record("first"))
                .is_ok()
        );
        assert_eq!(
            handle.record_submitted_line(context.clone(), record("second")),
            Err(RecordError::QueueFull)
        );

        assert_eq!(handle.take_warning().as_deref(), Some(WRITE_WARNING));
        service.shutdown().await;

        let rows = store.recent_raw_history(&context, 10).await.unwrap();
        assert_eq!(
            rows.into_iter()
                .map(|row| row.raw_input)
                .collect::<Vec<_>>(),
            ["first"]
        );
    }

    #[tokio::test]
    async fn shutdown_stops_worker_even_with_live_handle() {
        let store = in_memory_store().await;
        let service = UserStateService::spawn_with_store(store);
        let handle = service.handle();

        service.shutdown().await;

        assert!(
            handle
                .load_history(&UserContext::endpoint_only("mume.org:4242"))
                .await
                .is_err()
        );
        assert_eq!(handle.take_warning().as_deref(), Some(READ_WARNING));
    }

    #[tokio::test]
    async fn service_continues_after_failed_record_and_reports_warning() {
        let store = in_memory_store().await;
        let service = UserStateService::spawn_with_store(Arc::clone(&store));
        let handle = service.handle();
        let context = UserContext::endpoint_only("mume.org:4242");
        handle
            .record_submitted_line(
                context.clone(),
                SubmittedLine {
                    raw_input: "bad".to_owned(),
                    recalled_history: false,
                    repeat_count: 0,
                    fragments: vec![],
                },
            )
            .unwrap();
        handle
            .record_submitted_line(context.clone(), record("good"))
            .unwrap();
        let warning = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Some(warning) = handle.take_warning() {
                    break warning;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("write failure should surface a warning");
        assert!(warning.contains("input history persistence failed"));
        service.shutdown().await;

        let rows = store.recent_raw_history(&context, 10).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].raw_input, "good");
    }

    #[tokio::test]
    async fn history_load_observes_earlier_queued_record() {
        let store = in_memory_store().await;
        let service = UserStateService::spawn_with_store(Arc::clone(&store));
        let handle = service.handle();
        let context = UserContext::endpoint_only("mume.org:4242");
        handle
            .record_submitted_line(context.clone(), record("look"))
            .unwrap();

        assert_eq!(handle.load_history(&context).await.unwrap(), ["look"]);
        service.shutdown().await;
    }

    #[tokio::test]
    async fn started_history_load_excludes_later_queued_records() {
        let store = in_memory_store().await;
        let service = UserStateService::spawn_with_store(Arc::clone(&store));
        let handle = service.handle();
        let context = UserContext::endpoint_only("mume.org:4242");
        handle
            .record_submitted_line(context.clone(), record("before"))
            .unwrap();
        let load = handle.start_history_load(&context);
        handle
            .record_submitted_line(context.clone(), record("after"))
            .unwrap();

        assert_eq!(load.await.unwrap(), ["before"]);
        service.shutdown().await;

        let rows = store.recent_raw_history(&context, 10).await.unwrap();
        assert_eq!(
            rows.into_iter()
                .map(|row| row.raw_input)
                .collect::<Vec<_>>(),
            ["after", "before"]
        );
    }

    #[tokio::test]
    async fn history_load_failure_returns_error_and_warns() {
        let directory = tempfile::tempdir().unwrap();
        let config = UserStateConfig::from_directory(directory.path());
        let store = Arc::new(UserState::open_reader(config).await.unwrap());
        let service = UserStateService::spawn_with_store(store);
        let handle = service.handle();
        let context = UserContext::endpoint_only("mume.org:4242");

        assert!(handle.load_history(&context).await.is_err());
        assert_eq!(handle.take_warning().as_deref(), Some(READ_WARNING));
        service.shutdown().await;
    }

    #[tokio::test]
    async fn startup_open_failure_warns_and_rejects_commands() {
        let directory = tempfile::tempdir().unwrap();
        let blocking_home = directory.path().join("not-a-directory");
        std::fs::write(&blocking_home, "not a directory").unwrap();
        let config = UserStateConfig::from_directory(&blocking_home);
        let (sender, receiver) = mpsc::channel(COMMAND_QUEUE_CAPACITY);
        let warning = Arc::new(Mutex::new(None));
        let worker_warning = Arc::clone(&warning);
        let worker = tokio::spawn(async move {
            open_and_serve(config, receiver, worker_warning).await;
        });
        let service = UserStateService {
            handle: UserStateHandle { sender, warning },
            worker,
        };
        let handle = service.handle();
        let context = UserContext::endpoint_only("mume.org:4242");

        assert!(handle.load_history(&context).await.is_err());
        assert_eq!(handle.take_warning().as_deref(), Some(STARTUP_WARNING));
        assert_eq!(
            handle.record_submitted_line(context, record("look")),
            Err(RecordError::ServiceClosed)
        );
        service.shutdown().await;
    }

    #[tokio::test]
    async fn history_loader_returns_entries_oldest_to_newest_by_context() {
        let store = in_memory_store().await;
        let endpoint = UserContext::endpoint_only("mume.org:4242");
        let caster = endpoint.clone().with_character("Helfric");
        for raw in ["first", "second"] {
            store
                .record_submitted_line(&caster, raw, false, 1, &[])
                .await
                .unwrap();
        }
        store
            .record_submitted_line(&endpoint, "endpoint-only", false, 1, &[])
            .await
            .unwrap();
        store
            .record_submitted_line(
                &UserContext::Disconnected,
                "/scripts load mume/scripts/context.luau",
                false,
                1,
                &[],
            )
            .await
            .unwrap();

        let service = UserStateService::spawn_with_store(store);
        let handle = service.handle();
        assert_eq!(
            handle.load_history(&caster).await.unwrap(),
            ["first", "second"]
        );
        assert_eq!(
            handle.load_history(&endpoint).await.unwrap(),
            ["endpoint-only"]
        );
        assert_eq!(
            handle
                .load_history(&UserContext::Disconnected)
                .await
                .unwrap(),
            ["/scripts load mume/scripts/context.luau"]
        );
        service.shutdown().await;
    }
}
