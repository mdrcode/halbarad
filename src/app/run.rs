use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use halbarad::config::ConfigDocument;
use halbarad::in_memory::InMemoryConnection;
use halbarad::replay;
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

pub(crate) async fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("session") {
        return replay::run(&args[2..])
            .await
            .map_err(|error| -> Box<dyn Error> {
                Box::new(std::io::Error::other(error.to_string()))
            });
    }

    let (config_path, endpoint) = parse_args(&args).map_err(std::io::Error::other)?;
    let (shell, config_endpoint, scripts, script_root, gmcp_packages) = match config_path {
        Some(path) => {
            let config = ConfigDocument::from_file(path).map_err(std::io::Error::other)?;
            (
                config.shell,
                config.endpoint,
                config.scripts,
                Path::new(path).parent().map(Path::to_path_buf),
                config.gmcp_packages,
            )
        }
        None => (ShellConfig::default(), None, Vec::new(), None, None),
    };
    let endpoint = endpoint.map(str::to_owned).or(config_endpoint);
    let config = SupervisorConfig {
        shell,
        scripts,
        script_root,
        gmcp_packages,
        config_path: config_path.map(PathBuf::from),
    };

    if endpoint.is_none() && test_in_memory_fixture_enabled() {
        return run_supervisor(
            Some("in-memory".to_owned()),
            scripted(SessionEngine::new())?,
            AppConnection::InMemory(InMemoryConnection::new()),
            config,
            None,
        )
        .await;
    }

    let Some(endpoint) = endpoint else {
        return run_supervisor(
            None,
            scripted(SessionEngine::new())?,
            AppConnection::Disconnected,
            config,
            None,
        )
        .await;
    };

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
        .map(|diagnostics| Arc::new(diagnostics.logical_journal()) as Arc<dyn ProtocolEmitter>);

    let mut connection = TelnetConnection::new();
    if let Some(packages) = &config.gmcp_packages {
        connection = connection.with_gmcp_packages(packages.clone());
    }
    let result = run_supervisor(
        Some(endpoint),
        scripted(SessionEngine::new())?,
        AppConnection::Telnet(Box::new(connection)),
        config,
        emitter,
    )
    .await;
    if let Some(diagnostics) = diagnostics {
        diagnostics.shutdown().await;
    }
    result
}

fn test_in_memory_fixture_enabled() -> bool {
    std::env::var("HALBARAD_TEST_IN_MEMORY").ok().as_deref() == Some("1")
}

fn parse_args(args: &[String]) -> Result<(Option<&str>, Option<&str>), String> {
    let mut config = None;
    let mut endpoint = None;
    let mut args = args.iter().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--config" {
            config = Some(
                args.next()
                    .ok_or_else(|| "--config requires a path".to_owned())?
                    .as_str(),
            );
        } else if endpoint.is_none() {
            endpoint = Some(arg.as_str());
        } else {
            return Err(format!("unexpected argument: {arg}"));
        }
    }
    Ok((config, endpoint))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config_and_endpoint() {
        let args = |values: &[&str]| {
            values
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            parse_args(&args(&["halbarad", "--config", "shell.toml", "host:1"])).unwrap(),
            (Some("shell.toml"), Some("host:1"))
        );
        assert!(parse_args(&args(&["halbarad", "--config"])).is_err());
    }
}
