use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
use halbarad_engine::{Engine, EngineAction};
use halbarad_package::PackageManager;

use super::ScriptedEngine;
use crate::error::boxed_error;
use crate::host::ScriptHost;
use crate::outcome::ScriptLoadOutcome;
use crate::packages::lifecycle_notice;
use crate::packages::operations::{self, PreparedPackageLoad};

pub struct ConfigPreparationInput {
    manager: Option<PackageManager>,
}

impl ConfigPreparationInput {
    pub(crate) fn new(manager: Option<PackageManager>) -> Self {
        Self { manager }
    }

    pub async fn prepare(
        self,
        config_scripts: Vec<PathBuf>,
        script_root: Option<PathBuf>,
    ) -> PreparedConfigLoad {
        let scripts = prepare_scripts(config_scripts, script_root.as_deref());
        let packages = operations::prepare_all_packages(self.manager.as_ref());
        PreparedConfigLoad { scripts, packages }
    }
}

fn prepare_scripts(
    config_scripts: Vec<PathBuf>,
    script_root: Option<&Path>,
) -> Vec<PreparedConfigScript> {
    config_scripts
        .into_iter()
        .map(|script| {
            let identity = display_script_path(&script, script_root);
            let result = prepare_script_file(&script);
            PreparedConfigScript { identity, result }
        })
        .collect()
}

struct PreparedConfigScript {
    identity: String,
    result: Result<(PathBuf, String), String>,
}

pub struct PreparedConfigLoad {
    scripts: Vec<PreparedConfigScript>,
    packages: Vec<PreparedPackageLoad>,
}

fn prepare_script_file(script: &Path) -> Result<(PathBuf, String), String> {
    let canonical = fs::canonicalize(script)
        .with_context(|| format!("resolve script path {}", script.display()))
        .map_err(|error| format!("{error:#}"))?;
    let source = fs::read_to_string(&canonical)
        .with_context(|| format!("read script {}", canonical.display()))
        .map_err(|error| format!("{error:#}"))?;
    Ok((canonical, source))
}

impl<E> ScriptedEngine<E> {
    /// Load config scripts and then packages for startup.
    pub fn load_startup(
        &mut self,
        config_scripts: &[PathBuf],
        script_root: Option<&Path>,
    ) -> Vec<EngineAction> {
        let prepared = PreparedConfigLoad {
            scripts: prepare_scripts(config_scripts.to_vec(), script_root),
            packages: operations::prepare_all_packages(self.package_manager.as_ref()),
        };
        self.load_config_and_packages_prepared(prepared)
    }

    /// Reset the VM and load prepared config scripts + packages while keeping
    /// the current connection's engine hooks available.
    pub fn reload_config_connected_prepared(
        &mut self,
        gmcp_modules: Option<&[String]>,
        prepared: PreparedConfigLoad,
    ) -> crate::Result<Vec<EngineAction>> {
        let gmcp_was_ready = self.reset_vm()?;
        self.set_gmcp_baseline(gmcp_modules);
        let mut actions = self.load_config_and_packages_prepared(prepared);
        actions.insert(0, EngineAction::ClearCharacter);
        if gmcp_was_ready {
            actions.extend(self.activate_connected_gmcp());
        }
        Ok(actions)
    }

    /// Replace the disconnected VM and load prepared config scripts and packages.
    pub fn reload_config_disconnected_prepared(
        &mut self,
        gmcp_modules: Option<&[String]>,
        prepared: PreparedConfigLoad,
    ) -> crate::Result<Vec<EngineAction>>
    where
        E: Engine,
    {
        let now_ms = self.host.now_ms();
        self.host = ScriptHost::new(now_ms).map_err(|error| boxed_error(error.to_string()))?;
        self.set_gmcp_baseline(gmcp_modules);
        self.engine.reset_connection();
        self.package_states.clear_all();
        Ok(self.load_config_and_packages_prepared(prepared))
    }

    fn load_config_and_packages_prepared(
        &mut self,
        prepared: PreparedConfigLoad,
    ) -> Vec<EngineAction> {
        let mut actions = Vec::new();
        for script in prepared.scripts {
            let PreparedConfigScript { identity, result } = script;
            let loaded = match result {
                Ok((canonical, source)) => self
                    .load_prepared_script_if_needed(canonical, source)
                    .map_err(|error| format!("{error}")),
                Err(error) => Err(error),
            };
            match loaded {
                Ok(loaded) => {
                    if !loaded.loaded {
                        continue;
                    }
                    let ScriptLoadOutcome {
                        actions: script_actions,
                        banner,
                        ..
                    } = loaded;
                    actions.extend(script_actions);
                    actions.push(lifecycle_notice("Loaded", &identity, banner.as_deref()));
                }
                Err(error) => {
                    actions.push(EngineAction::Error(format!("script failed: {error}")));
                }
            }
        }
        actions.extend(
            operations::load_all_prepared(
                prepared.packages,
                &mut self.package_states,
                &mut self.host,
            )
            .into_iter()
            .map(EngineAction::from),
        );
        actions
    }
}

fn display_script_path(path: &Path, script_root: Option<&Path>) -> String {
    if let Some(root) = script_root
        && let Ok(relative) = path.strip_prefix(root)
    {
        return relative.display().to_string();
    }
    std::env::current_dir()
        .ok()
        .and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_path_buf))
        .unwrap_or_else(|| path.to_path_buf())
        .display()
        .to_string()
}
