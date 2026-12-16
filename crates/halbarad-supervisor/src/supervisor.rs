use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use crate::config::ConfigDocument;
use halbarad_command::Command;
use halbarad_connection::{MudConnection, ProtocolEmitter, TelnetConnection};
use halbarad_engine::{MudEngine, TelnetEngine};
use halbarad_shell::{Notice, ShellConfig, TerminalShell};
use halbarad_user_state::{ContextAware, ContextTracker, UserStateService};

use super::connection::{AppConnection, normalize_endpoint, switch_transport};
use super::event_loop;
use super::help;
use super::notice::{apply_notice, usage_text};
use super::outcome::ShellOutcome;
use super::scripts::load_config_scripts;
use super::{AppEngine, boxed_error, scripted};

#[derive(Default)]
pub struct SupervisorConfig {
    pub(crate) shell: ShellConfig,
    pub(crate) scripts: Vec<PathBuf>,
    pub(crate) script_root: Option<PathBuf>,
    pub(crate) gmcp_packages: Option<Vec<String>>,
    pub(crate) config_path: Option<PathBuf>,
}

impl SupervisorConfig {
    pub fn telnet_connection(&self) -> TelnetConnection {
        let connection = TelnetConnection::new();
        match &self.gmcp_packages {
            Some(packages) => connection.with_gmcp_packages(packages.clone()),
            None => connection,
        }
    }
}

pub fn load_config(
    config_path: Option<PathBuf>,
    endpoint: Option<String>,
) -> Result<(SupervisorConfig, Option<String>), Box<dyn std::error::Error + Send + Sync>> {
    let Some(path) = config_path else {
        return Ok((SupervisorConfig::default(), endpoint));
    };

    let document = ConfigDocument::from_file(&path).map_err(std::io::Error::other)?;
    let script_root = path.parent().map(|parent| parent.to_path_buf());
    let endpoint = endpoint.or(document.endpoint);
    let config = SupervisorConfig {
        shell: document.shell,
        scripts: document.scripts,
        script_root,
        gmcp_packages: document.gmcp_packages,
        config_path: Some(path),
    };
    Ok((config, endpoint))
}

struct Supervisor {
    config: SupervisorConfig,
    emitter: Option<Arc<dyn ProtocolEmitter>>,
    engine: AppEngine,
    connection: AppConnection,
    endpoint: Option<String>,
    shell_endpoint: String,
    context: ContextTracker,
    epoch: Instant,
    pending_notices: Vec<Notice>,
    first_shell: bool,
    user_state: UserStateService,
}

impl Supervisor {
    async fn switch_endpoint(&mut self, new_endpoint: &str) -> Option<Notice> {
        if self.endpoint.as_deref() == Some(new_endpoint) {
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

        match scripted(TelnetEngine::new()) {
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
                        self.endpoint = Some(new_endpoint.to_owned());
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

    async fn run(&mut self) -> anyhow::Result<()> {
        let run_result: anyhow::Result<()> = loop {
            let preserve_screen = !self.first_shell;
            self.first_shell = false;
            let notices = std::mem::take(&mut self.pending_notices);
            let outcome = {
                let mut ui = TerminalShell::open(
                    &self.shell_endpoint,
                    self.config.shell.clone(),
                    preserve_screen,
                    Some(self.user_state.handle()),
                )
                .map_err(boxed_error)?;
                ui.context_changed(self.context.current());
                for notice in notices {
                    apply_notice(&mut ui, notice)?;
                }
                let result = event_loop::run(
                    &mut ui,
                    &mut self.engine,
                    &mut self.connection,
                    &mut self.context,
                    &self.shell_endpoint,
                    self.epoch,
                )
                .await;
                let finish = ui.finish();
                let outcome = result?;
                finish.map_err(boxed_error)?;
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
                    if self.connection.is_connected()
                        && self.endpoint.as_deref() == Some(new_endpoint.as_str())
                    {
                        self.pending_notices.push(Notice::info(format!(
                            "already connected to {}",
                            new_endpoint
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
                    self.connection = AppConnection::disconnected();
                    self.engine.reset_connection();
                    self.shell_endpoint = "disconnected".to_owned();
                    self.context.disconnect();
                }
            }
        };

        let close_result = self.connection.close().await;
        run_result?;
        close_result?;
        Ok(())
    }
}

pub async fn run_supervisor(
    endpoint: Option<String>,
    engine: AppEngine,
    connection: AppConnection,
    config: SupervisorConfig,
    emitter: Option<Arc<dyn ProtocolEmitter>>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    run_supervisor_inner(endpoint, engine, connection, config, emitter)
        .await
        .map_err(|error| error.into_boxed_dyn_error())
}

async fn run_supervisor_inner(
    endpoint: Option<String>,
    mut engine: AppEngine,
    mut connection: AppConnection,
    mut config: SupervisorConfig,
    emitter: Option<Arc<dyn ProtocolEmitter>>,
) -> anyhow::Result<()> {
    connection.set_protocol_emitter(emitter.clone());
    if let Some(endpoint) = &endpoint {
        let dial_endpoint = normalize_endpoint(endpoint);
        connection.connect(&dial_endpoint).await?;
    }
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
    let (shell_endpoint, context) = match &endpoint {
        Some(endpoint) => (endpoint.clone(), ContextTracker::new(endpoint)),
        None => ("disconnected".to_owned(), ContextTracker::disconnected()),
    };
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
        user_state: UserStateService::spawn(),
    };
    let result = supervisor.run().await;
    supervisor.user_state.shutdown().await;
    result
}
