use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use halbarad::config::ConfigDocument;
use halbarad::demo::InMemoryConnection;
use halbarad::{
    Command, MudConnection, MudEngine, Notice, ProtocolEmitter, SessionEngine, ShellConfig,
    TelnetConnection, TerminalShell,
};
use halbarad_diagnostics::{Diagnostics, DiagnosticsConfig};

use super::AppEngine;
use super::ShellOutcome;
use super::connection::{AppConnection, normalize_endpoint, switch_transport};
use super::scripts::{load_config_scripts, scripted};
use super::session::run_session;
use crate::help;

struct SupervisorConfig {
    shell: ShellConfig,
    scripts: Vec<PathBuf>,
    script_root: Option<PathBuf>,
    gmcp_packages: Option<Vec<String>>,
    config_path: Option<PathBuf>,
}

fn run_supervisor(
    runtime: &tokio::runtime::Runtime,
    mut endpoint: String,
    mut engine: AppEngine,
    mut connection: AppConnection,
    mut config: SupervisorConfig,
    emitter: Option<Arc<dyn ProtocolEmitter>>,
) -> Result<(), Box<dyn Error>> {
    connection.set_protocol_emitter(emitter.clone());
    runtime.block_on(connection.connect(&endpoint))?;
    help::apply(&mut config.shell);
    engine.set_script_root(config.script_root.clone());

    let mut pending_notices = Vec::new();
    if let Some(path) = &config.config_path {
        pending_notices.push(Notice::info(format!("Loaded: {}", path.display())));
    }
    load_config_scripts(
        runtime,
        &mut engine,
        &mut connection,
        &config.scripts,
        false,
        &mut pending_notices,
    );
    let mut shell_endpoint = endpoint.clone();
    let mut epoch = Instant::now();
    let mut first_shell = true;
    let run_result: Result<(), Box<dyn Error>> = loop {
        let preserve_screen = !first_shell;
        first_shell = false;
        let notices = std::mem::take(&mut pending_notices);
        let outcome = {
            let mut ui = TerminalShell::open(
                &shell_endpoint,
                config.shell.clone(),
                preserve_screen,
                notices,
            )?;
            let result = runtime.block_on(run_session(
                &mut ui,
                &mut engine,
                &mut connection,
                &shell_endpoint,
                epoch,
            ));
            let finish = ui.finish();
            let outcome = result?;
            finish?;
            outcome
        };
        match outcome {
            ShellOutcome::Quit => break Ok(()),
            ShellOutcome::ReloadConfig(requested) => {
                let path = requested.or_else(|| config.config_path.clone());
                let Some(path) = path else {
                    pending_notices.push(Notice::warning(format!(
                        "no config loaded; usage: {}",
                        Command::Config.usage()
                    )));
                    continue;
                };
                match ConfigDocument::from_file(&path) {
                    Ok(document) => {
                        config.shell = document.shell;
                        help::apply(&mut config.shell);
                        config.scripts = document.scripts;
                        config.script_root = path.parent().map(|parent| parent.to_path_buf());
                        config.gmcp_packages = document.gmcp_packages;
                        engine.set_script_root(config.script_root.clone());
                        pending_notices.push(Notice::info(format!("Reloaded: {}", path.display())));
                        config.config_path = Some(path);

                        // A connected session keeps its transport. A disconnected
                        // session may reconnect from the config document.
                        if !connection.is_connected()
                            && let Some(new_endpoint) = document.endpoint
                        {
                            if new_endpoint == endpoint {
                                match switch_transport(
                                    runtime,
                                    &mut connection,
                                    &new_endpoint,
                                    emitter.as_ref(),
                                    config.gmcp_packages.as_deref(),
                                ) {
                                    Ok(notice) => {
                                        if let Some(notice) = notice {
                                            pending_notices.push(notice);
                                        }
                                        engine.reset_connection();
                                        shell_endpoint = new_endpoint;
                                    }
                                    Err(notice) => pending_notices.push(notice),
                                }
                            } else {
                                match scripted(SessionEngine::new()) {
                                    Ok(mut new_engine) => {
                                        new_engine.set_script_root(config.script_root.clone());
                                        match switch_transport(
                                            runtime,
                                            &mut connection,
                                            &new_endpoint,
                                            emitter.as_ref(),
                                            config.gmcp_packages.as_deref(),
                                        ) {
                                            Ok(notice) => {
                                                if let Some(notice) = notice {
                                                    pending_notices.push(notice);
                                                }
                                                engine = new_engine;
                                                endpoint = new_endpoint.clone();
                                                shell_endpoint = new_endpoint;
                                                epoch = Instant::now();
                                            }
                                            Err(notice) => pending_notices.push(notice),
                                        }
                                    }
                                    Err(error) => {
                                        pending_notices
                                            .push(Notice::error(format!("engine failed: {error}")));
                                    }
                                }
                            }
                        }

                        load_config_scripts(
                            runtime,
                            &mut engine,
                            &mut connection,
                            &config.scripts,
                            true,
                            &mut pending_notices,
                        );
                    }
                    Err(error) => {
                        pending_notices.push(Notice::error(format!("config failed: {error}")))
                    }
                }
            }
            ShellOutcome::Connect(new_endpoint) => {
                if connection.is_connected() && new_endpoint == endpoint {
                    pending_notices.push(Notice::info(format!("already connected to {endpoint}")));
                } else if new_endpoint == endpoint {
                    match switch_transport(
                        runtime,
                        &mut connection,
                        &new_endpoint,
                        emitter.as_ref(),
                        config.gmcp_packages.as_deref(),
                    ) {
                        Ok(notice) => {
                            if let Some(notice) = notice {
                                pending_notices.push(notice);
                            }
                            engine.reset_connection();
                            shell_endpoint = new_endpoint;
                        }
                        Err(notice) => pending_notices.push(notice),
                    }
                } else {
                    match scripted(SessionEngine::new()) {
                        Ok(mut new_engine) => {
                            new_engine.set_script_root(config.script_root.clone());
                            match switch_transport(
                                runtime,
                                &mut connection,
                                &new_endpoint,
                                emitter.as_ref(),
                                config.gmcp_packages.as_deref(),
                            ) {
                                Ok(notice) => {
                                    if let Some(notice) = notice {
                                        pending_notices.push(notice);
                                    }
                                    engine = new_engine;
                                    endpoint = new_endpoint.clone();
                                    shell_endpoint = new_endpoint;
                                    epoch = Instant::now();
                                }
                                Err(notice) => pending_notices.push(notice),
                            }
                        }
                        Err(error) => {
                            pending_notices.push(Notice::error(format!("engine failed: {error}")));
                        }
                    }
                }
            }
            ShellOutcome::Disconnect => {
                if let Err(error) = runtime.block_on(connection.close()) {
                    pending_notices.push(Notice::error(format!("disconnect failed: {error}")));
                }
                connection = AppConnection::Disconnected;
                engine.reset_connection();
                shell_endpoint = "disconnected".to_owned();
            }
        }
    };

    let close_result = runtime.block_on(connection.close());
    run_result?;
    close_result?;
    Ok(())
}

pub(crate) fn run(
    runtime: &tokio::runtime::Runtime,
    endpoint: Option<String>,
    shell_config: ShellConfig,
    scripts: Vec<PathBuf>,
    script_root: Option<PathBuf>,
    gmcp_packages: Option<Vec<String>>,
    config_path: Option<PathBuf>,
) -> Result<(), Box<dyn Error>> {
    match endpoint {
        // The in-memory transport is startup-only; no runtime endpoint selects it.
        None => run_supervisor(
            runtime,
            "in-memory".to_owned(),
            scripted(SessionEngine::new())?,
            AppConnection::InMemory(InMemoryConnection::new()),
            SupervisorConfig {
                shell: shell_config,
                scripts,
                script_root,
                gmcp_packages,
                config_path: config_path.clone(),
            },
            None,
        ),
        Some(endpoint) => {
            let endpoint = normalize_endpoint(&endpoint);
            let diagnostics = match Diagnostics::start(DiagnosticsConfig::from_env()) {
                Ok(diagnostics) => Some(diagnostics),
                Err(error) => {
                    tracing::error!(error = %error, "diagnostics disabled");
                    None
                }
            };
            let emitter = diagnostics
                .as_ref()
                .filter(|diagnostics| diagnostics.is_enabled())
                .map(|diagnostics| {
                    Arc::new(diagnostics.logical_journal()) as Arc<dyn ProtocolEmitter>
                });

            let mut connection = TelnetConnection::new();
            if let Some(packages) = &gmcp_packages {
                connection = connection.with_gmcp_packages(packages.clone());
            }
            let result = run_supervisor(
                runtime,
                endpoint,
                scripted(SessionEngine::new())?,
                AppConnection::Telnet(Box::new(connection)),
                SupervisorConfig {
                    shell: shell_config,
                    scripts,
                    script_root,
                    gmcp_packages,
                    config_path: config_path.clone(),
                },
                emitter,
            );
            if let Some(diagnostics) = diagnostics {
                runtime.block_on(diagnostics.shutdown());
            }
            result
        }
    }
}
