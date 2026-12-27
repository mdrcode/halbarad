use std::path::{Path, PathBuf};

use halbarad_engine::{Engine, EngineAction};

use super::ScriptedEngine;
use crate::error::boxed_error;
use crate::host::ScriptHost;
use crate::outcome::ScriptLoadOutcome;
use crate::packages::{PackageOutcome, lifecycle_notice, operations};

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

impl<E> ScriptedEngine<E> {
    /// Load config scripts and then packages for startup.
    pub fn load_startup(
        &mut self,
        config_scripts: &[PathBuf],
        script_root: Option<&Path>,
    ) -> ConfigLoadOutcome {
        self.load_config_and_packages(config_scripts, script_root)
    }

    /// Reset the VM and load config scripts + packages while keeping the
    /// current connection's engine hooks available.
    pub fn reload_config_connected(
        &mut self,
        gmcp_modules: Option<&[String]>,
        config_scripts: &[PathBuf],
        script_root: Option<&Path>,
    ) -> crate::Result<ConfigLoadOutcome> {
        let gmcp_was_ready = self.reset_vm()?;
        self.set_gmcp_baseline(gmcp_modules);
        let mut outcome = self.load_config_and_packages(config_scripts, script_root);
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

    /// Replace the disconnected VM and load config scripts + packages.
    pub fn reload_config_disconnected(
        &mut self,
        gmcp_modules: Option<&[String]>,
        config_scripts: &[PathBuf],
        script_root: Option<&Path>,
    ) -> crate::Result<ConfigLoadOutcome>
    where
        E: Engine,
    {
        let now_ms = self.host.now_ms();
        self.host = ScriptHost::new(now_ms).map_err(|error| boxed_error(error.to_string()))?;
        self.invalidate_package_job();
        self.set_gmcp_baseline(gmcp_modules);
        self.engine.reset_connection();
        self.package_states.clear_all();
        Ok(self.load_config_and_packages(config_scripts, script_root))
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
