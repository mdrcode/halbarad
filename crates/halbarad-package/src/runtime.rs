//! Package runtime: one coordinating object for package state, jobs, and
//! script reconciliation.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use halbarad_engine::{EngineAction, TelnetEngine};
use halbarad_script::ScriptedEngine;
use tokio::task::JoinHandle;

use crate::{GitBackend, PackageManager, Result};

mod commands;
mod state;

pub use state::{LoadedScript, PackageLoadState};

use state::{PackageRuntimeState, script_identity};

const BUSY_ERROR: &str = "another package operation is in progress; wait for it to finish";

/// A package operation expressed without slash-command syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageRequest {
    List,
    Info(String),
    Add {
        source: String,
        alias: Option<String>,
    },
    AddLocal {
        path: PathBuf,
        alias: Option<String>,
    },
    Remove(String),
    Check(Option<String>),
    Update(Option<String>),
    Load(String),
    Reload(String),
}

impl PackageRequest {
    fn is_background(&self) -> bool {
        matches!(
            self,
            Self::Add { .. } | Self::AddLocal { .. } | Self::Check(_) | Self::Update(_)
        )
    }
}

/// Completion of one background package operation. Pass to
/// [`PackageRuntime::finish_operation`] on the event loop.
pub struct PackageOperationResult {
    result: std::result::Result<commands::PackagePreparation, String>,
}

/// Package runtime owned by the supervisor.
pub struct PackageRuntime {
    manager: Option<PackageManager>,
    state: PackageRuntimeState,
    job: Option<JoinHandle<commands::PackagePreparation>>,
}

impl PackageRuntime {
    pub fn open(home: impl Into<PathBuf>, git: Arc<dyn GitBackend>) -> Result<Self> {
        let manager = PackageManager::open(home, git)?;
        Ok(Self {
            manager: Some(manager),
            state: PackageRuntimeState::default(),
            job: None,
        })
    }

    /// A runtime with no package storage configured.
    pub fn disabled() -> Self {
        Self {
            manager: None,
            state: PackageRuntimeState::default(),
            job: None,
        }
    }

    pub fn is_configured(&self) -> bool {
        self.manager.is_some()
    }

    pub fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn state(&self, alias: &str) -> PackageLoadState<'_> {
        self.state.state(alias)
    }

    pub fn is_loaded(&self, alias: &str) -> bool {
        self.state.is_loaded(alias)
    }

    pub fn clear_loaded(&mut self) {
        self.state.clear_all();
    }

    pub fn script_identity(&self, path: &Path) -> String {
        script_identity(path, &self.state)
    }

    pub fn package_for_script(&self, path: &Path) -> Option<&str> {
        self.state.owner_for_path(path).map(|(alias, _)| alias)
    }

    /// Execute synchronous package operations inline and start one background
    /// job for network/validation operations. Returns immediate actions.
    pub fn execute(
        &mut self,
        request: PackageRequest,
        session: &mut ScriptedEngine<TelnetEngine>,
    ) -> Vec<EngineAction> {
        if self.job.is_some() {
            return vec![EngineAction::Error(BUSY_ERROR.to_owned())];
        }
        if request.is_background() {
            let Some(manager) = self.manager.clone() else {
                return vec![commands::storage_unavailable_action()];
            };
            self.job = Some(tokio::spawn(commands::prepare(request, Some(manager))));
            Vec::new()
        } else {
            commands::execute_sync(request, self.manager.as_mut(), session, &mut self.state)
        }
    }

    /// Wait for the active background operation. Stays pending while idle.
    pub async fn wait_operation(&mut self) -> PackageOperationResult {
        let result = match self.job.as_mut() {
            Some(handle) => handle.await.map_err(|error| error.to_string()),
            None => std::future::pending().await,
        };
        self.job = None;
        PackageOperationResult { result }
    }

    pub fn finish_operation(
        &mut self,
        result: PackageOperationResult,
        session: &mut ScriptedEngine<TelnetEngine>,
    ) -> Vec<EngineAction> {
        match result.result {
            Ok(prepared) => commands::apply(prepared, &mut self.manager, session, &mut self.state),
            Err(reason) => vec![EngineAction::Error(format!(
                "package operation failed: {reason}"
            ))],
        }
    }

    /// Load every installed package into the current script VM.
    pub fn load_all(&mut self, session: &mut ScriptedEngine<TelnetEngine>) -> Vec<EngineAction> {
        commands::load_all(self.manager.as_ref(), &mut self.state, session)
    }
}

impl Drop for PackageRuntime {
    fn drop(&mut self) {
        if let Some(handle) = self.job.take() {
            handle.abort();
        }
    }
}

pub fn lifecycle_notice(verb: &str, path: &str, banner: Option<&str>) -> EngineAction {
    let mut text = format!("{verb}: {path}");
    if let Some(banner) = banner.filter(|banner| !banner.is_empty()) {
        text.push_str(" [");
        text.push_str(banner);
        text.push(']');
    }
    EngineAction::Notice(text)
}
