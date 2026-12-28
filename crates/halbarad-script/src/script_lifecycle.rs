//! Background preparation for `/scripts load` and `/scripts reload`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use anyhow::Context;

use crate::packages::package_identity;

/// A script lifecycle request expressed without slash-command syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptOperation {
    Load { path: String },
    Reload { path: String },
}

pub struct ScriptPreparationInput {
    operation: ScriptOperation,
    package_owners: BTreeMap<PathBuf, String>,
    loaded_paths: BTreeSet<PathBuf>,
}

impl ScriptPreparationInput {
    pub(crate) fn new(
        operation: ScriptOperation,
        package_owners: BTreeMap<PathBuf, String>,
        loaded_paths: BTreeSet<PathBuf>,
    ) -> Self {
        Self {
            operation,
            package_owners,
            loaded_paths,
        }
    }

    pub async fn prepare(self) -> PreparedScriptOperation {
        PreparedScriptOperation::new(prepare_inner(
            self.operation,
            self.package_owners,
            self.loaded_paths,
        ))
    }
}

pub(crate) enum PreparedScriptPlan {
    PackageManaged {
        identity: String,
        alias: String,
    },
    Error {
        verb: &'static str,
        path: String,
        message: String,
    },
    Load {
        input_path: String,
        canonical: PathBuf,
        source: String,
    },
    Reload {
        input_path: String,
        canonical: PathBuf,
        source: String,
    },
}

pub struct PreparedScriptOperation {
    plan: PreparedScriptPlan,
}

impl PreparedScriptOperation {
    pub(crate) fn new(plan: PreparedScriptPlan) -> Self {
        Self { plan }
    }

    pub(crate) fn into_plan(self) -> PreparedScriptPlan {
        self.plan
    }
}

fn prepare_inner(
    operation: ScriptOperation,
    package_owners: BTreeMap<PathBuf, String>,
    loaded_paths: BTreeSet<PathBuf>,
) -> PreparedScriptPlan {
    let (verb, path) = match &operation {
        ScriptOperation::Load { path } => ("load", path.as_str()),
        ScriptOperation::Reload { path } => ("reload", path.as_str()),
    };
    let canonical =
        match fs::canonicalize(path).with_context(|| format!("resolve script path {path}")) {
            Ok(canonical) => canonical,
            Err(error) => {
                return PreparedScriptPlan::Error {
                    verb,
                    path: path.to_owned(),
                    message: format!("{error:#}"),
                };
            }
        };
    if let Some(alias) = package_owners.get(&canonical) {
        return PreparedScriptPlan::PackageManaged {
            identity: package_identity(alias, &canonical),
            alias: alias.clone(),
        };
    }
    let already_loaded = loaded_paths.contains(&canonical);
    match (&operation, already_loaded) {
        (ScriptOperation::Load { .. }, true) => {
            return PreparedScriptPlan::Error {
                verb,
                path: path.to_owned(),
                message: format!("script already loaded: {}", canonical.display()),
            };
        }
        (ScriptOperation::Reload { .. }, false) => {
            return PreparedScriptPlan::Error {
                verb,
                path: path.to_owned(),
                message: format!("script not loaded: {}", canonical.display()),
            };
        }
        _ => {}
    }
    let source = match fs::read_to_string(&canonical)
        .with_context(|| format!("read script {}", canonical.display()))
    {
        Ok(source) => source,
        Err(error) => {
            return PreparedScriptPlan::Error {
                verb,
                path: path.to_owned(),
                message: format!("{error:#}"),
            };
        }
    };
    match operation {
        ScriptOperation::Load { path } => PreparedScriptPlan::Load {
            input_path: path,
            canonical,
            source,
        },
        ScriptOperation::Reload { .. } => PreparedScriptPlan::Reload {
            input_path: path.to_owned(),
            canonical,
            source,
        },
    }
}
