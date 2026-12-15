use std::error::Error;
use std::sync::Arc;
use std::time::Instant;

use halbarad::config::ConfigDocument;
use halbarad_command::Command;
use halbarad_connection::{MudConnection, ProtocolEmitter};
use halbarad_engine::{MudEngine, SessionEngine};
use halbarad_shell::{Notice, TerminalShell};

use super::connection::{AppConnection, normalize_endpoint, switch_transport};
use super::context::ContextTracker;
use super::engine::{AppEngine, scripted};
use super::event_loop;
use super::help;
use super::notice::{apply_notice, usage_text};
use super::outcome::ShellOutcome;
use super::run::SupervisorConfig;
use super::scripts::load_config_scripts;
use super::user_state::{UserStateService, load_history};

struct Supervisor {
    config: SupervisorConfig,
    emitter: Option<Arc<dyn ProtocolEmitter>>,
    engine: AppEngine,
    connection: AppConnection,
    endpoint: String,
    shell_endpoint: String,
    context: ContextTracker,
    epoch: Instant,
    pending_notices: Vec<Notice>,
    first_shell: bool,
    user_state: Option<UserStateService>,
}

impl Supervisor {
    async fn switch_endpoint(&mut self, new_endpoint: &str) -> Option<Notice> {
        if new_endpoint == self.endpoint.as_str() {
            return match switch_transport(
                &mut self.connection,
                new_endpoint,
                self.emitter.as_ref(),
                self.config.gmcp_packages.as_deref(),
            )
            .await
            {
                Ok(notice) => {
                    self.engine.reset_connection();
                    self.shell_endpoint = new_endpoint.to_owned();
                    self.context.set_endpoint(new_endpoint);
                    notice
                }
                Err(notice) => Some(notice),
            };
        }

        match scripted(SessionEngine::new()) {
            Ok(mut new_engine) => {
                new_engine.set_script_root(self.config.script_root.clone());
                match switch_transport(
                    &mut self.connection,
                    new_endpoint,
                    self.emitter.as_ref(),
                    self.config.gmcp_packages.as_deref(),
                )
                .await
                {
                    Ok(notice) => {
                        self.engine = new_engine;
                        self.endpoint = new_endpoint.to_owned();
                        self.shell_endpoint = new_endpoint.to_owned();
                        self.context.set_endpoint(new_endpoint);
                        self.epoch = Instant::now();
                        notice
                    }
                    Err(notice) => Some(notice),
                }
            }
            Err(error) => Some(Notice::error(format!("engine failed: {error}"))),
        }
    }

    async fn run(&mut self) -> Result<(), Box<dyn Error>> {
        let run_result: Result<(), Box<dyn Error>> = loop {
            let preserve_screen = !self.first_shell;
            self.first_shell = false;
            let notices = std::mem::take(&mut self.pending_notices);
            let outcome = {
                let mut ui = TerminalShell::open(
                    &self.shell_endpoint,
                    self.config.shell.clone(),
                    preserve_screen,
                )?;
                load_history(&mut ui, self.user_state.as_ref(), self.context.current()).await;
                for notice in notices {
                    apply_notice(&mut ui, notice)?;
                }
                let result = event_loop::run(
                    &mut ui,
                    &mut self.engine,
                    &mut self.connection,
                    &mut self.context,
                    self.user_state.as_ref(),
                    &self.shell_endpoint,
                    self.epoch,
                )
                .await;
                let finish = ui.finish();
                let outcome = result?;
                finish?;
                outcome
            };
            match outcome {
                ShellOutcome::Quit => break Ok(()),
                ShellOutcome::ReloadConfig(requested) => {
                    let path = requested.or_else(|| self.config.config_path.clone());
                    let Some(path) = path else {
                        self.pending_notices.push(Notice::warning(format!(
                            "no config loaded; {}",
                            usage_text(Command::Config)
                        )));
                        continue;
                    };
                    match ConfigDocument::from_file(&path) {
                        Ok(document) => {
                            self.config.shell = document.shell;
                            help::apply(&mut self.config.shell);
                            self.config.scripts = document.scripts;
                            self.config.script_root =
                                path.parent().map(|parent| parent.to_path_buf());
                            self.config.gmcp_packages = document.gmcp_packages;
                            self.engine.set_script_root(self.config.script_root.clone());
                            self.pending_notices
                                .push(Notice::info(format!("Reloaded: {}", path.display())));
                            self.config.config_path = Some(path);

                            // A connected session keeps its transport. A disconnected
                            // session may reconnect from the config document.
                            if !self.connection.is_connected()
                                && let Some(new_endpoint) = document.endpoint
                                && let Some(notice) = self.switch_endpoint(&new_endpoint).await
                            {
                                self.pending_notices.push(notice);
                            }

                            load_config_scripts(
                                &mut self.engine,
                                &mut self.connection,
                                &self.config.scripts,
                                true,
                                &mut self.pending_notices,
                            )
                            .await;
                        }
                        Err(error) => self
                            .pending_notices
                            .push(Notice::error(format!("config failed: {error}"))),
                    }
                }
                ShellOutcome::Connect(new_endpoint) => {
                    if self.connection.is_connected() && new_endpoint == self.endpoint {
                        self.pending_notices.push(Notice::info(format!(
                            "already connected to {}",
                            self.endpoint
                        )));
                    } else if let Some(notice) = self.switch_endpoint(&new_endpoint).await {
                        self.pending_notices.push(notice);
                    }
                }
                ShellOutcome::Disconnect => {
                    if let Err(error) = self.connection.close().await {
                        self.pending_notices
                            .push(Notice::error(format!("disconnect failed: {error}")));
                    }
                    self.connection = AppConnection::Disconnected;
                    self.engine.reset_connection();
                    self.shell_endpoint = "disconnected".to_owned();
                    self.context.clear_character();
                }
            }
        };

        let close_result = self.connection.close().await;
        run_result?;
        close_result?;
        Ok(())
    }
}

pub(super) async fn run_supervisor(
    endpoint: String,
    mut engine: AppEngine,
    mut connection: AppConnection,
    mut config: SupervisorConfig,
    emitter: Option<Arc<dyn ProtocolEmitter>>,
) -> Result<(), Box<dyn Error>> {
    connection.set_protocol_emitter(emitter.clone());
    let dial_endpoint = normalize_endpoint(&endpoint);
    connection.connect(&dial_endpoint).await?;
    help::apply(&mut config.shell);
    engine.set_script_root(config.script_root.clone());

    let mut pending_notices = Vec::new();
    if let Some(path) = &config.config_path {
        pending_notices.push(Notice::info(format!("Loaded: {}", path.display())));
    }
    load_config_scripts(
        &mut engine,
        &mut connection,
        &config.scripts,
        false,
        &mut pending_notices,
    )
    .await;
    let (user_state, persistence_notice) = match UserStateService::open_default().await {
        Ok(service) => (Some(service), None),
        Err(error) => {
            tracing::warn!(%error, "user-state persistence disabled");
            (
                None,
                Some(Notice::warning(
                    "input history persistence disabled (see diagnostics log)",
                )),
            )
        }
    };
    if let Some(notice) = persistence_notice {
        pending_notices.push(notice);
    }
    let shell_endpoint = endpoint.clone();
    let context = ContextTracker::new(&endpoint);
    let mut supervisor = Supervisor {
        config,
        emitter,
        engine,
        connection,
        shell_endpoint,
        context,
        endpoint,
        epoch: Instant::now(),
        pending_notices,
        first_shell: true,
        user_state,
    };
    let result = supervisor.run().await;
    if let Some(service) = supervisor.user_state.take() {
        service.shutdown().await;
    }
    result
}
