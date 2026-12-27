use halbarad_package::PackageManager;
use tokio::task::JoinHandle;

use super::PackageOperation;
use super::operations::{self, PackagePreparation};

pub struct PackageJobResult {
    generation: u64,
    result: Result<PackagePreparation, String>,
}

pub(crate) struct PackageJob {
    handle: Option<JoinHandle<PackagePreparation>>,
    generation: u64,
    job_generation: Option<u64>,
}

impl PackageJob {
    pub(crate) fn new() -> Self {
        Self {
            handle: None,
            generation: 0,
            job_generation: None,
        }
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.handle.is_some()
    }

    pub(crate) fn start(&mut self, operation: PackageOperation, manager: PackageManager) {
        debug_assert!(!self.is_busy(), "package job already running");
        self.job_generation = Some(self.generation);
        self.handle = Some(tokio::spawn(operations::prepare(operation, Some(manager))));
    }

    pub(crate) async fn wait(&mut self) -> PackageJobResult {
        let result = match self.handle.as_mut() {
            Some(handle) => handle.await.map_err(|error| error.to_string()),
            None => std::future::pending().await,
        };
        self.handle = None;
        let generation = self.job_generation.take().unwrap_or(self.generation);
        PackageJobResult { generation, result }
    }

    pub(crate) fn accept(
        &self,
        result: PackageJobResult,
    ) -> Option<Result<PackagePreparation, String>> {
        (result.generation == self.generation).then_some(result.result)
    }

    pub(crate) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.job_generation = None;
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

impl Drop for PackageJob {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}
