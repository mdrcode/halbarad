use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use halbarad::demo::InMemoryConnection;
use halbarad_connection::{ProtocolEmitter, TelnetConnection};
use halbarad_diagnostics::{Diagnostics, DiagnosticsConfig};
use halbarad_engine::SessionEngine;
use halbarad_shell::ShellConfig;

use super::connection::AppConnection;
use super::engine::scripted;
use super::supervisor::run_supervisor;

pub(super) struct SupervisorConfig {
    pub(super) shell: ShellConfig,
    pub(super) scripts: Vec<PathBuf>,
    pub(super) script_root: Option<PathBuf>,
    pub(super) gmcp_packages: Option<Vec<String>>,
    pub(super) config_path: Option<PathBuf>,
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
