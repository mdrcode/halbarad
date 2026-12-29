use std::future::Future;
use std::pin::Pin;

use halbarad_shell::Shell;
use halbarad_user_state::{SubmittedLine, UserContext, UserStateHandle};

type PendingHistory = Pin<Box<dyn Future<Output = anyhow::Result<Vec<String>>> + Send + 'static>>;

/// Owns the current context's persisted-history load and write side effects.
///
/// The shell keeps live submissions in its own history layer. This coordinator
/// only starts one older-history snapshot per context and hands completed
/// entries to the shell; changing context drops the pending snapshot.
pub(super) struct HistoryCoordinator {
    handle: UserStateHandle,
    applied_context: Option<UserContext>,
    pending: Option<PendingHistory>,
}

impl HistoryCoordinator {
    pub(super) fn new(handle: UserStateHandle) -> Self {
        Self {
            handle,
            applied_context: None,
            pending: None,
        }
    }

    /// Start a context transition; returns whether the active context changed.
    fn begin_context(&mut self, context: &UserContext) -> bool {
        if self.applied_context.as_ref() == Some(context) {
            return false;
        }
        self.applied_context = Some(context.clone());
        self.pending = Some(self.handle.start_history_load(context));
        true
    }

    /// Apply a context transition: clear shell history and start one load for it.
    /// Returns whether the active context changed.
    pub(super) fn sync<S: Shell>(&mut self, ui: &mut S, context: &UserContext) -> bool {
        let changed = self.begin_context(context);
        if changed {
            ui.clear_history();
        }
        changed
    }

    pub(super) fn record(&self, context: UserContext, submitted_line: SubmittedLine) {
        if let Err(error) = self.handle.record_submitted_line(context, submitted_line) {
            tracing::warn!(%error, "submitted line not queued");
        }
    }

    pub(super) fn take_warning(&self) -> Option<String> {
        self.handle.take_warning()
    }

    /// Wait for the current context's restored history, if a load is pending.
    pub(super) async fn wait_loaded(&mut self) -> Option<Vec<String>> {
        let result = match self.pending.as_mut() {
            Some(future) => future.as_mut().await,
            None => {
                std::future::pending::<()>().await;
                return None;
            }
        };
        self.pending = None;
        result.ok()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use halbarad_user_state::{UserState, UserStateOptions, UserStateService};

    use super::*;

    fn submitted(raw_input: &str) -> SubmittedLine {
        SubmittedLine {
            raw_input: raw_input.to_owned(),
            recalled_history: false,
            repeat_count: 1,
            fragments: Vec::new(),
        }
    }

    #[tokio::test]
    async fn context_changes_drop_pending_loads_and_restore_current_snapshot() {
        let store = Arc::new(
            UserState::open(UserStateOptions::in_memory())
                .await
                .unwrap(),
        );
        let first = UserContext::endpoint_only("first.example:1");
        let second = UserContext::endpoint_only("second.example:2");
        store
            .record_submitted_line(&first, "first-old", false, 1, &[])
            .await
            .unwrap();
        store
            .record_submitted_line(&second, "second-old", false, 1, &[])
            .await
            .unwrap();
        let service = UserStateService::spawn_with_store(Arc::clone(&store));
        let mut history = HistoryCoordinator::new(service.handle());

        assert!(history.begin_context(&first));
        assert!(!history.begin_context(&first));
        assert!(history.begin_context(&second));
        assert_eq!(
            history.wait_loaded().await,
            Some(vec!["second-old".to_owned()])
        );

        history.record(second.clone(), submitted("second-new"));
        service.shutdown().await;

        let rows = store.recent_raw_history(&second, 10).await.unwrap();
        assert_eq!(
            rows.into_iter()
                .map(|row| row.raw_input)
                .collect::<Vec<_>>(),
            ["second-new", "second-old"]
        );
    }
}
