use std::path::{Path, PathBuf};
use std::sync::Arc;

use halbarad_script::{ConfigPreparationInput as EngineConfigPreparationInput, PreparedConfigLoad};

use super::SupervisorConfig;
use super::connection::normalize_endpoint;
use super::help;

pub(crate) type ConfigLoader = Arc<dyn Fn(&Path) -> anyhow::Result<SupervisorConfig> + Send + Sync>;

pub(crate) struct ConfigPreparationInput {
    path: PathBuf,
    loader: Option<ConfigLoader>,
    package_home: Option<PathBuf>,
    engine: EngineConfigPreparationInput,
}

impl ConfigPreparationInput {
    pub(crate) fn new(
        path: PathBuf,
        loader: Option<ConfigLoader>,
        package_home: Option<PathBuf>,
        engine: EngineConfigPreparationInput,
    ) -> Self {
        Self {
            path,
            loader,
            package_home,
            engine,
        }
    }

    pub(crate) async fn prepare(self) -> PreparedConfigLoadCommand {
        let loaded = match self.loader.as_ref() {
            Some(loader) => loader(&self.path),
            None => Err(anyhow::anyhow!("config loader is not configured")),
        };
        let mut config = match loaded {
            Ok(config) => config,
            Err(error) => {
                return PreparedConfigLoadCommand::Failed {
                    notice: format!("config failed: {error:#}"),
                };
            }
        };
        config.package_home = self.package_home;
        help::apply(&mut config.shell);
        if config.shell.transcript_lines == 0 {
            return PreparedConfigLoadCommand::Failed {
                notice: "config failed: shell.transcript_lines must be at least 1".to_owned(),
            };
        }
        let configured_endpoint = config
            .endpoint
            .take()
            .map(|endpoint| normalize_endpoint(&endpoint));
        let scripts = config.scripts.clone();
        let script_root = config.script_root.clone();
        let prepared = self.engine.prepare(scripts, script_root).await;
        PreparedConfigLoadCommand::Ready(Box::new(PreparedConfigReady {
            path: self.path,
            config,
            configured_endpoint,
            prepared,
        }))
    }
}

pub(crate) struct PreparedConfigReady {
    pub(crate) path: PathBuf,
    pub(crate) config: SupervisorConfig,
    pub(crate) configured_endpoint: Option<String>,
    pub(crate) prepared: PreparedConfigLoad,
}

pub(crate) enum PreparedConfigLoadCommand {
    Failed { notice: String },
    Ready(Box<PreparedConfigReady>),
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::thread::ThreadId;

    use halbarad_engine::{EngineAction, TelnetEngine};
    use halbarad_script::{ConfigLoadEffect, ScriptedEngine};
    use halbarad_shell::ShellConfig;

    use super::*;
    use crate::commands::CommandCompletion;
    use crate::job::JobSlot;

    #[tokio::test]
    async fn config_preparation_runs_loader_and_reads_scripts_off_loop() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("prepared.luau");
        std::fs::write(&script, "prepared_config = 11").unwrap();
        let config_path = dir.path().join("profile.toml");

        let loader_path = config_path.clone();
        let loader_script = script.clone();
        let loader_root = dir.path().to_path_buf();
        let loader_thread = Arc::new(Mutex::new(None::<ThreadId>));
        let record_thread = Arc::clone(&loader_thread);
        let loader: ConfigLoader = Arc::new(move |requested: &Path| {
            assert_eq!(requested, loader_path.as_path());
            *record_thread.lock().unwrap() = Some(std::thread::current().id());
            Ok(SupervisorConfig {
                shell: ShellConfig::default(),
                scripts: vec![loader_script.clone()],
                script_root: Some(loader_root.clone()),
                gmcp_modules: None,
                config_path: Some(loader_path.clone()),
                endpoint: None,
                package_home: None,
            })
        });

        let main_thread = std::thread::current().id();
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let input = ConfigPreparationInput::new(
            config_path,
            Some(loader),
            None,
            engine.config_preparation_input(),
        );
        let mut jobs = JobSlot::<CommandCompletion>::new();
        jobs.try_start("config reload", async move {
            Ok::<_, String>(CommandCompletion::Config(input.prepare().await))
        })
        .unwrap();
        let completion = jobs.completion().await.unwrap();
        let CommandCompletion::Config(PreparedConfigLoadCommand::Ready(ready)) = completion else {
            panic!("expected prepared config");
        };
        assert_ne!(loader_thread.lock().unwrap().unwrap(), main_thread);

        std::fs::remove_file(&script).unwrap();
        let outcome = engine
            .reload_config_disconnected_prepared(
                ready.config.gmcp_modules.as_deref(),
                ready.prepared,
            )
            .unwrap();
        assert!(outcome.effects.iter().any(|effect| matches!(
            effect,
            ConfigLoadEffect::Action {
                action: EngineAction::Notice(text),
                ..
            } if text == "Loaded: prepared.luau"
        )));
        assert_eq!(
            engine
                .global_json("prepared_config")
                .unwrap()
                .unwrap()
                .value,
            serde_json::json!(11)
        );
    }

    #[tokio::test]
    async fn config_preparation_reports_validation_failures() {
        let config_path = PathBuf::from("profile.toml");
        let loader: ConfigLoader = Arc::new(move |_| {
            Ok(SupervisorConfig {
                shell: ShellConfig {
                    transcript_lines: 0,
                    ..ShellConfig::default()
                },
                ..SupervisorConfig::default()
            })
        });
        let engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let input = ConfigPreparationInput::new(
            config_path,
            Some(loader),
            None,
            engine.config_preparation_input(),
        );
        match input.prepare().await {
            PreparedConfigLoadCommand::Failed { notice } => {
                assert_eq!(
                    notice,
                    "config failed: shell.transcript_lines must be at least 1"
                );
            }
            PreparedConfigLoadCommand::Ready(_) => panic!("expected validation failure"),
        }
    }
}
