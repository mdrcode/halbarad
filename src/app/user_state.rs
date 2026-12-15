use std::sync::{Arc, Mutex};
use std::time::Duration;

use halbarad_shell::{ShellSubmission, TerminalShell};
use halbarad_user_state::{InputExpansion, InputFragment, UserContext, UserState, UserStateConfig};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const HISTORY_RECALL_LIMIT: usize = 5_000;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const READ_WARNING: &str =
    "input history could not be loaded; history may be missing (see diagnostics log)";
const WRITE_WARNING: &str =
    "input history persistence failed; recent input may not be saved (see diagnostics log)";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FragmentDraft {
    fragment: String,
    repeat_count: u32,
    expansions: Vec<String>,
}

/// In-memory submission captured while the app dispatches and flushes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SubmissionDraft {
    raw_input: String,
    recalled_history: bool,
    repeat_count: u32,
    fragments: Vec<FragmentDraft>,
}

impl SubmissionDraft {
    pub(super) fn from_shell(submission: ShellSubmission) -> Self {
        Self {
            raw_input: submission.raw_input,
            recalled_history: submission.recalled_history,
            repeat_count: submission.repeat_count,
            fragments: submission
                .fragments
                .into_iter()
                .map(|fragment| FragmentDraft {
                    fragment: fragment.fragment,
                    repeat_count: fragment.repeat_count,
                    expansions: Vec::new(),
                })
                .collect(),
        }
    }

    pub(super) fn fragment_count(&self) -> usize {
        self.fragments.len()
    }

    pub(super) fn fragment_text(&self, index: usize) -> &str {
        &self.fragments[index].fragment
    }

    pub(super) fn set_expansions(&mut self, index: usize, expansions: Vec<String>) {
        self.fragments[index].expansions = expansions;
    }

    pub(super) fn into_record(
        self,
        context: UserContext,
        include_expansions: bool,
    ) -> SubmissionRecord {
        SubmissionRecord {
            context,
            raw_input: self.raw_input,
            recalled_history: self.recalled_history,
            repeat_count: self.repeat_count,
            fragments: self
                .fragments
                .into_iter()
                .map(|fragment| InputFragment {
                    fragment: fragment.fragment,
                    repeat_count: fragment.repeat_count,
                    expansions: if include_expansions {
                        fragment
                            .expansions
                            .into_iter()
                            .map(|expanded_input| InputExpansion { expanded_input })
                            .collect()
                    } else {
                        Vec::new()
                    },
                })
                .collect(),
        }
    }
}

#[derive(Debug)]
pub(super) struct SubmissionRecord {
    context: UserContext,
    raw_input: String,
    recalled_history: bool,
    repeat_count: u32,
    fragments: Vec<InputFragment>,
}

/// Fail-open runtime handle around the durable user-state facade and writer task.
pub(super) struct UserStateService {
    store: Arc<UserState>,
    sender: mpsc::UnboundedSender<SubmissionRecord>,
    writer: JoinHandle<()>,
    warning: Arc<Mutex<Option<String>>>,
}

impl UserStateService {
    pub(super) async fn open_default() -> anyhow::Result<Self> {
        let config = UserStateConfig::from_env()?;
        let writer_store = Arc::new(UserState::open(config.clone()).await?);
        let reader_store = Arc::new(UserState::open_reader(config).await?);
        Ok(Self::start_with_stores(reader_store, writer_store))
    }

    #[cfg(test)]
    pub(super) fn start(store: Arc<UserState>) -> Self {
        Self::start_with_stores(Arc::clone(&store), store)
    }

    fn start_with_stores(reader_store: Arc<UserState>, writer_store: Arc<UserState>) -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        let warning = Arc::new(Mutex::new(None));
        let writer_warning = Arc::clone(&warning);
        let writer = tokio::spawn(async move {
            writer_loop(writer_store, receiver, writer_warning).await;
        });
        Self {
            store: reader_store,
            sender,
            writer,
            warning,
        }
    }

    pub(super) fn record(&self, submission: SubmissionRecord) {
        if self.sender.send(submission).is_err() {
            tracing::warn!("user-state writer unavailable; dropping submission record");
            set_warning(&self.warning, WRITE_WARNING);
        }
    }

    pub(super) fn take_warning(&self) -> Option<String> {
        self.warning
            .lock()
            .ok()
            .and_then(|mut warning| warning.take())
    }

    pub(super) async fn recent_raw_history(
        &self,
        context: &UserContext,
    ) -> anyhow::Result<Vec<String>> {
        let rows = self
            .store
            .recent_raw_history(context, HISTORY_RECALL_LIMIT)
            .await?;
        Ok(rows.into_iter().rev().map(|row| row.raw_input).collect())
    }

    pub(super) async fn shutdown(self) {
        let Self {
            store: _,
            sender,
            writer,
            warning: _,
        } = self;
        drop(sender);
        match tokio::time::timeout(SHUTDOWN_TIMEOUT, writer).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "user-state writer task failed"),
            Err(_) => tracing::warn!("user-state writer shutdown timed out"),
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

async fn writer_loop(
    store: Arc<UserState>,
    mut receiver: mpsc::UnboundedReceiver<SubmissionRecord>,
    warning: Arc<Mutex<Option<String>>>,
) {
    let mut consecutive_failures = 0usize;
    while let Some(record) = receiver.recv().await {
        let result = store
            .record_submission(
                &record.context,
                &record.raw_input,
                record.recalled_history,
                record.repeat_count,
                &record.fragments,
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
}

/// Replace the shell's history with persisted raw history for the exact context.
pub(super) async fn load_history(
    ui: &mut TerminalShell,
    service: Option<&UserStateService>,
    context: &UserContext,
) {
    let entries = recall_entries(service, context).await;
    ui.replace_history(entries);
}

async fn recall_entries(service: Option<&UserStateService>, context: &UserContext) -> Vec<String> {
    match service {
        Some(service) => match service.recent_raw_history(context).await {
            Ok(entries) => entries,
            Err(error) => {
                tracing::warn!(%error, "user-state history load failed");
                set_warning(&service.warning, READ_WARNING);
                Vec::new()
            }
        },
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_shell::{ShellFragment, ShellSubmission};

    async fn in_memory_store() -> Arc<UserState> {
        Arc::new(
            UserState::open(UserStateConfig::in_memory())
                .await
                .expect("open in-memory user state"),
        )
    }

    #[test]
    fn draft_keeps_expansions_only_when_flushed() {
        let submission = ShellSubmission {
            raw_input: "shoot".to_owned(),
            recalled_history: true,
            repeat_count: 1,
            fragments: vec![ShellFragment {
                fragment: "shoot".to_owned(),
                repeat_count: 1,
            }],
        };
        let mut draft = SubmissionDraft::from_shell(submission);
        draft.set_expansions(0, vec!["shoot bear".to_owned(), "look".to_owned()]);
        let context = UserContext::endpoint_only("mume.org:4242");

        let flushed = draft.clone().into_record(context.clone(), true);
        assert_eq!(flushed.fragments[0].expansions.len(), 2);
        assert_eq!(
            flushed.fragments[0].expansions[0].expanded_input,
            "shoot bear"
        );
        assert!(flushed.recalled_history);

        let short_circuited = draft.into_record(context, false);
        assert!(short_circuited.fragments[0].expansions.is_empty());
        assert_eq!(short_circuited.fragments[0].fragment, "shoot");
    }

    #[tokio::test]
    async fn writer_persists_queued_submissions_and_shutdown_drains() {
        let store = in_memory_store().await;
        let service = UserStateService::start(Arc::clone(&store));
        let context = UserContext::endpoint_only("mume.org:4242");
        service.record(SubmissionRecord {
            context: context.clone(),
            raw_input: "look".to_owned(),
            recalled_history: false,
            repeat_count: 1,
            fragments: vec![InputFragment {
                fragment: "look".to_owned(),
                repeat_count: 1,
                expansions: vec![InputExpansion {
                    expanded_input: "look".to_owned(),
                }],
            }],
        });
        service.shutdown().await;

        let rows = store.recent_raw_history(&context, 10).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].raw_input, "look");
    }

    #[tokio::test]
    async fn writer_continues_after_failed_record_and_reports_warning() {
        let store = in_memory_store().await;
        let service = UserStateService::start(Arc::clone(&store));
        let context = UserContext::endpoint_only("mume.org:4242");
        service.record(SubmissionRecord {
            context: context.clone(),
            raw_input: "bad".to_owned(),
            recalled_history: false,
            repeat_count: 0,
            fragments: vec![],
        });
        service.record(SubmissionRecord {
            context: context.clone(),
            raw_input: "good".to_owned(),
            recalled_history: false,
            repeat_count: 1,
            fragments: vec![],
        });
        let warning = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Some(warning) = service.take_warning() {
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
    async fn history_load_failure_clears_entries_and_warns() {
        let directory = tempfile::tempdir().unwrap();
        let config = UserStateConfig::from_path(directory.path().join("halbarad.db"));
        let store = Arc::new(UserState::open_reader(config).await.unwrap());
        let service = UserStateService::start(store);
        let context = UserContext::endpoint_only("mume.org:4242");

        assert!(recall_entries(Some(&service), &context).await.is_empty());
        assert_eq!(service.take_warning().as_deref(), Some(READ_WARNING));
        service.shutdown().await;
    }

    #[tokio::test]
    async fn history_loader_returns_entries_oldest_to_newest_by_context() {
        let store = in_memory_store().await;
        let endpoint = UserContext::endpoint_only("mume.org:4242");
        let caster = endpoint.clone().with_character("Helfric");
        for raw in ["first", "second"] {
            store
                .record_submission(&caster, raw, false, 1, &[])
                .await
                .unwrap();
        }
        store
            .record_submission(&endpoint, "endpoint-only", false, 1, &[])
            .await
            .unwrap();

        let service = UserStateService::start(store);
        assert_eq!(
            service.recent_raw_history(&caster).await.unwrap(),
            ["first", "second"]
        );
        assert_eq!(
            service.recent_raw_history(&endpoint).await.unwrap(),
            ["endpoint-only"]
        );
        service.shutdown().await;
    }
}
