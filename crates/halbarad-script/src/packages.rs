//! Package requests, operation orchestration, and package load state.

use std::path::PathBuf;

use halbarad_engine::EngineAction;

mod job;
pub(crate) mod operations;
mod result;
mod state;

pub use job::PackageJobResult;
pub use result::{PackageHint, PackageOutcome};
pub use state::{LoadedScript, PackageLoadState};

pub(crate) use job::PackageJob;
pub(crate) use state::{PackageLoadStates, script_identity};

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

impl PackageOperation {
    pub(crate) fn is_background(&self) -> bool {
        matches!(
            self,
            Self::Add { .. } | Self::AddLocal { .. } | Self::Check(_) | Self::Update(_)
        )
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
