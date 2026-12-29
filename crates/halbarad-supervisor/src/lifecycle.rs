use std::future::Future;
use std::pin::Pin;

use super::notice::busy_message;
use super::outcome::ShellOutcome;

pub(super) struct LifecycleSlot {
    active: Option<ActiveLifecycle>,
}

struct ActiveLifecycle {
    label: String,
    future: Pin<Box<dyn Future<Output = ShellOutcome>>>,
}

impl LifecycleSlot {
    pub(super) fn new() -> Self {
        Self { active: None }
    }

    #[cfg(test)]
    pub(super) fn is_busy(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn busy_message(&self) -> Option<String> {
        self.active
            .as_ref()
            .map(|active| busy_message(&active.label))
    }

    pub(super) fn start<F>(&mut self, label: impl Into<String>, work: F)
    where
        F: Future<Output = ShellOutcome> + 'static,
    {
        assert!(self.active.is_none(), "lifecycle transition already active");
        self.active = Some(ActiveLifecycle {
            label: label.into(),
            future: Box::pin(work),
        });
    }

    pub(super) async fn completion(&mut self) -> ShellOutcome {
        let outcome = match self.active.as_mut() {
            Some(active) => active.future.as_mut().await,
            None => std::future::pending().await,
        };
        self.active = None;
        outcome
    }
}
