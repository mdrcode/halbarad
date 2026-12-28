use std::future::Future;
use std::io;

use tokio::sync::mpsc::{self, UnboundedReceiver};

pub(crate) struct JobSlot<T> {
    active: Option<ActiveJob<T>>,
}

struct ActiveJob<T> {
    label: String,
    receiver: UnboundedReceiver<Result<T, String>>,
}

#[derive(Debug)]
pub(crate) enum StartError {
    Busy { active: String },
    Spawn(io::Error),
}

impl StartError {
    pub(crate) fn into_message(self) -> String {
        match self {
            Self::Busy { active } => busy_message(&active),
            Self::Spawn(error) => format!("failed to start background job: {error}"),
        }
    }
}

pub(crate) fn busy_message(active: &str) -> String {
    format!("{active} is still running; wait for it to finish")
}

impl<T> JobSlot<T> {
    pub(crate) fn new() -> Self {
        Self { active: None }
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn active_label(&self) -> Option<&str> {
        self.active.as_ref().map(|active| active.label.as_str())
    }
}

impl<T: Send + 'static> JobSlot<T> {
    pub(crate) fn try_start<F>(
        &mut self,
        label: impl Into<String>,
        work: F,
    ) -> Result<(), StartError>
    where
        F: Future<Output = Result<T, String>> + Send + 'static,
    {
        if let Some(active) = &self.active {
            return Err(StartError::Busy {
                active: active.label.clone(),
            });
        }
        let label = label.into();
        let (sender, receiver) = mpsc::unbounded_channel();
        std::thread::Builder::new()
            .name("halbarad-job".to_owned())
            .spawn(move || {
                let result = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime.block_on(work),
                    Err(error) => Err(format!("create background runtime: {error}")),
                };
                let _ = sender.send(result);
            })
            .map_err(StartError::Spawn)?;
        self.active = Some(ActiveJob { label, receiver });
        Ok(())
    }

    pub(crate) async fn completion(&mut self) -> Result<T, String> {
        let received = match self.active.as_mut() {
            Some(active) => active.receiver.recv().await,
            None => return std::future::pending().await,
        };
        self.active = None;
        match received {
            Some(result) => result,
            None => Err("background job ended without producing a result".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::sync::oneshot;

    use super::*;

    #[tokio::test]
    async fn starts_and_completes_one_job() {
        let mut slot: JobSlot<u32> = JobSlot::new();
        assert!(!slot.is_busy());
        slot.try_start("test job", async { Ok::<u32, String>(7) })
            .unwrap();
        assert!(slot.is_busy());
        assert_eq!(slot.active_label(), Some("test job"));
        assert_eq!(slot.completion().await, Ok(7));
        assert!(!slot.is_busy());
    }

    #[tokio::test]
    async fn rejects_another_job_while_active() {
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let mut slot: JobSlot<u32> = JobSlot::new();
        slot.try_start("first job", async move {
            let _ = started_tx.send(());
            let _ = release_rx.await;
            Ok::<u32, String>(9)
        })
        .unwrap();
        started_rx.await.unwrap();

        match slot.try_start("second job", async { Ok::<u32, String>(1) }) {
            Err(StartError::Busy { active }) => assert_eq!(active, "first job"),
            Err(StartError::Spawn(error)) => panic!("unexpected spawn error: {error}"),
            Ok(()) => panic!("second job should be refused while the slot is busy"),
        }

        release_tx.send(()).unwrap();
        assert_eq!(slot.completion().await, Ok(9));
        assert!(!slot.is_busy());
    }

    #[tokio::test]
    async fn reports_job_failure_and_clears_slot() {
        let mut slot: JobSlot<u32> = JobSlot::new();
        slot.try_start("failing job", async {
            Err::<u32, String>("boom".to_owned())
        })
        .unwrap();
        assert_eq!(slot.completion().await, Err("boom".to_owned()));
        assert!(!slot.is_busy());
        slot.try_start("next job", async { Ok::<u32, String>(1) })
            .unwrap();
        assert_eq!(slot.completion().await, Ok(1));
    }

    #[tokio::test]
    async fn runs_work_on_a_worker_thread() {
        let event_loop_thread = std::thread::current().id();
        let mut slot = JobSlot::new();
        slot.try_start("thread job", async move {
            Ok::<_, String>(std::thread::current().id())
        })
        .unwrap();
        let worker_thread = slot.completion().await.unwrap();
        assert_ne!(worker_thread, event_loop_thread);
    }

    #[tokio::test]
    async fn blocking_work_does_not_block_event_loop_timers() {
        let mut slot = JobSlot::new();
        slot.try_start("blocking job", async {
            std::thread::sleep(Duration::from_millis(50));
            Ok::<_, String>(())
        })
        .unwrap();
        let started = std::time::Instant::now();
        tokio::time::sleep(Duration::from_millis(5)).await;
        assert!(started.elapsed() < Duration::from_millis(50));
        slot.completion().await.unwrap();
    }
}
