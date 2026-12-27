use std::future::Future;

use tokio::task::{JoinError, JoinHandle};

/// Owns one in-flight background job and exposes its result to the event loop.
pub(super) struct SupervisorJob<T> {
    handle: Option<JoinHandle<T>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SupervisorJobBusy;

impl<T> SupervisorJob<T> {
    pub(super) fn new() -> Self {
        Self { handle: None }
    }

    pub(super) fn is_active(&self) -> bool {
        self.handle.is_some()
    }

    /// Wait for the active job; stay pending while the slot is empty.
    pub(super) async fn join(&mut self) -> Result<T, JoinError> {
        match self.handle.as_mut() {
            Some(handle) => handle.await,
            None => std::future::pending().await,
        }
    }

    pub(super) fn cancel(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

impl<T: Send + 'static> SupervisorJob<T> {
    pub(super) fn start<F>(&mut self, future: F) -> Result<(), SupervisorJobBusy>
    where
        F: Future<Output = T> + Send + 'static,
    {
        if self.is_active() {
            return Err(SupervisorJobBusy);
        }
        self.handle = Some(tokio::spawn(future));
        Ok(())
    }
}

impl<T> Drop for SupervisorJob<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn job_enforces_single_flight_and_reports_results_and_panics() {
        let mut job = SupervisorJob::new();
        assert!(job.start(async { 7 }).is_ok());
        assert_eq!(job.start(async { 8 }), Err(SupervisorJobBusy));
        assert_eq!(job.join().await.unwrap(), 7);
        job.cancel();
        assert!(!job.is_active());

        assert!(job.start(async { panic!("boom") }).is_ok());
        assert!(job.join().await.unwrap_err().is_panic());
        job.cancel();
    }
}
