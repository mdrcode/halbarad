use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
use halbarad_engine::{Engine, EngineAction};
use halbarad_package::PackageManager;

use super::ScriptedEngine;
use crate::error::boxed_error;
use crate::host::ScriptHost;
use crate::outcome::ScriptLoadOutcome;
use crate::packages::operations::{self, PreparedPackageLoad};
use crate::packages::{PackageOutcome, lifecycle_notice};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigLoadOrigin {
    Script,
    Callback,
}

#[derive(Debug)]
pub enum ConfigLoadEffect {
    Action {
        origin: ConfigLoadOrigin,
        action: EngineAction,
    },
    Package(PackageOutcome),
}

#[derive(Debug, Default)]
pub struct ConfigLoadOutcome {
    pub leading_actions: Vec<EngineAction>,
    pub effects: Vec<ConfigLoadEffect>,
    pub trailing_actions: Vec<EngineAction>,
}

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
        let scripts = config_scripts
            .into_iter()
            .map(|script| {
                let identity = display_script_path(&script, script_root.as_deref());
                let result = prepare_script_file(&script);
                PreparedConfigScript { identity, result }
            })
            .collect();
        let packages = operations::prepare_all_packages(self.manager.as_ref());
        PreparedConfigLoad { scripts, packages }
    }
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
    ) -> ConfigLoadOutcome {
        self.load_config_and_packages(config_scripts, script_root)
    }

    /// Reset the VM and load prepared config scripts + packages while keeping
    /// the current connection's engine hooks available.
    pub fn reload_config_connected_prepared(
        &mut self,
        gmcp_modules: Option<&[String]>,
        prepared: PreparedConfigLoad,
    ) -> crate::Result<ConfigLoadOutcome> {
        let gmcp_was_ready = self.reset_vm()?;
        self.set_gmcp_baseline(gmcp_modules);
        let mut outcome = self.load_config_and_packages_prepared(prepared);
        outcome
            .leading_actions
            .insert(0, EngineAction::ClearCharacter);
        if gmcp_was_ready {
            outcome
                .trailing_actions
                .extend(self.activate_connected_gmcp());
        }
        Ok(outcome)
    }

    /// Replace the disconnected VM and load prepared config scripts and packages.
    pub fn reload_config_disconnected_prepared(
        &mut self,
        gmcp_modules: Option<&[String]>,
        prepared: PreparedConfigLoad,
    ) -> crate::Result<ConfigLoadOutcome>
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
    ) -> ConfigLoadOutcome {
        let mut outcome = ConfigLoadOutcome::default();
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
                        actions,
                        callback_actions,
                        banner,
                        ..
                    } = loaded;
                    for action in actions {
                        outcome.effects.push(ConfigLoadEffect::Action {
                            origin: ConfigLoadOrigin::Script,
                            action,
                        });
                    }
                    outcome.effects.push(ConfigLoadEffect::Action {
                        origin: ConfigLoadOrigin::Script,
                        action: lifecycle_notice("Loaded", &identity, banner.as_deref()),
                    });
                    for action in callback_actions {
                        outcome.effects.push(ConfigLoadEffect::Action {
                            origin: ConfigLoadOrigin::Callback,
                            action,
                        });
                    }
                }
                Err(error) => outcome.effects.push(ConfigLoadEffect::Action {
                    origin: ConfigLoadOrigin::Script,
                    action: EngineAction::Error(format!("script failed: {error}")),
                }),
            }
        }
        let package_actions = operations::load_all_prepared(
            prepared.packages,
            &mut self.package_states,
            &mut self.host,
        );
        for action in package_actions {
            outcome.effects.push(ConfigLoadEffect::Package(action));
        }
        outcome
    }

    fn load_config_and_packages(
        &mut self,
        config_scripts: &[PathBuf],
        script_root: Option<&Path>,
    ) -> ConfigLoadOutcome {
        let mut outcome = ConfigLoadOutcome::default();
        for script in config_scripts {
            match self.load_script(script) {
                Ok(loaded) => {
                    let ScriptLoadOutcome {
                        loaded: did_load,
                        actions,
                        callback_actions,
                        banner,
                    } = loaded;
                    if !did_load {
                        continue;
                    }
                    let identity = display_script_path(script, script_root);
                    for action in actions {
                        outcome.effects.push(ConfigLoadEffect::Action {
                            origin: ConfigLoadOrigin::Script,
                            action,
                        });
                    }
                    outcome.effects.push(ConfigLoadEffect::Action {
                        origin: ConfigLoadOrigin::Script,
                        action: lifecycle_notice("Loaded", &identity, banner.as_deref()),
                    });
                    for action in callback_actions {
                        outcome.effects.push(ConfigLoadEffect::Action {
                            origin: ConfigLoadOrigin::Callback,
                            action,
                        });
                    }
                }
                Err(error) => outcome.effects.push(ConfigLoadEffect::Action {
                    origin: ConfigLoadOrigin::Script,
                    action: EngineAction::Error(format!("script failed: {error}")),
                }),
            }
        }
        let package_actions = operations::load_all(
            self.package_manager.as_ref(),
            &mut self.package_states,
            &mut self.host,
        );
        for action in package_actions {
            outcome.effects.push(ConfigLoadEffect::Package(action));
        }
        outcome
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
