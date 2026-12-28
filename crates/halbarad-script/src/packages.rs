//! Package requests, operation orchestration, and package load state.

use std::path::PathBuf;

use halbarad_engine::EngineAction;
use halbarad_package::PackageManager;

pub(crate) mod operations;
mod result;
mod state;

pub use result::{PackageHint, PackageOutcome};
pub use state::{LoadedScript, PackageLoadState};

pub(crate) use state::{PackageLoadStates, package_identity, script_identity};

/// A package operation expressed without slash-command syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageOperation {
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

/// Owned input for a background package preparation.
pub struct PackagePreparationInput {
    plan: operations::PackagePreparationPlan,
    manager: Option<PackageManager>,
}

impl PackagePreparationInput {
    pub(crate) fn new(
        plan: operations::PackagePreparationPlan,
        manager: Option<PackageManager>,
    ) -> Self {
        Self { plan, manager }
    }

    pub async fn prepare(self) -> PreparedPackageOperation {
        PreparedPackageOperation::new(operations::prepare(self.plan, self.manager).await)
    }
}

/// Prepared package work waiting for on-loop application.
pub struct PreparedPackageOperation {
    inner: operations::PackagePreparation,
}

impl PreparedPackageOperation {
    pub(crate) fn new(inner: operations::PackagePreparation) -> Self {
        Self { inner }
    }

    pub(crate) fn into_inner(self) -> operations::PackagePreparation {
        self.inner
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
