use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use app::{AppConnection, SupervisorConfig, run_supervisor, scripted};
use config::ConfigDocument;
use halbarad_connection::{ProtocolEmitter, TelnetConnection};
use halbarad_diagnostics::{Diagnostics, DiagnosticsConfig};
use halbarad_engine::TelnetEngine;

mod app;
mod config;
mod diagnostics;
mod in_memory;
mod telemetry;

use in_memory::InMemoryConnection;

#[derive(Debug, PartialEq, Eq)]
enum Invocation {
    Run(LaunchOptions),
    Diagnostics(Vec<String>),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let _telemetry = telemetry::init()?;
    telemetry::install_panic_hook();

    match parse_args(std::env::args().skip(1)).map_err(std::io::Error::other)? {
        Invocation::Diagnostics(args) => diagnostics::run(&args).await?,
        Invocation::Run(options) => run(options).await?,
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct LaunchOptions {
    config_path: Option<PathBuf>,
    endpoint: Option<String>,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Invocation, String> {
    let mut args = args.into_iter().peekable();
    if args.peek().is_some_and(|arg| arg == "diagnostics") {
        args.next();
        return Ok(Invocation::Diagnostics(args.collect()));
    }

    let mut config_path = None;
    let mut endpoint = None;
    while let Some(arg) = args.next() {
        if arg == "--config" {
            config_path = Some(PathBuf::from(
                args.next()
                    .ok_or_else(|| "--config requires a path".to_owned())?,
            ));
        } else if endpoint.is_none() {
            endpoint = Some(arg);
        } else {
            return Err(format!("unexpected argument: {arg}"));
        }
    }
    Ok(Invocation::Run(LaunchOptions {
        config_path,
        endpoint,
    }))
}

fn load_config(
    options: LaunchOptions,
) -> Result<(SupervisorConfig, Option<String>), Box<dyn Error>> {
    let LaunchOptions {
        config_path,
        endpoint,
    } = options;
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

async fn run(options: LaunchOptions) -> Result<(), Box<dyn Error>> {
    let (config, endpoint) = load_config(options)?;

    if endpoint.is_none() && test_in_memory_fixture_enabled() {
        return run_supervisor(
            Some("in-memory".to_owned()),
            scripted(TelnetEngine::new())?,
            AppConnection::InMemory(InMemoryConnection::new()),
            config,
            None,
        )
        .await;
    }

    let Some(endpoint) = endpoint else {
        return run_supervisor(
            None,
            scripted(TelnetEngine::new())?,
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
        scripted(TelnetEngine::new())?,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(values: &[&str]) -> Result<Invocation, String> {
        parse_args(values.iter().map(|value| (*value).to_owned()))
    }

    #[test]
    fn parses_config_and_endpoint() {
        assert_eq!(
            parse(&["--config", "shell.toml", "host:1"]).unwrap(),
            Invocation::Run(LaunchOptions {
                config_path: Some(PathBuf::from("shell.toml")),
                endpoint: Some("host:1".to_owned()),
            })
        );
        assert!(parse(&["--config"]).is_err());
    }

    #[test]
    fn parses_diagnostics_arguments() {
        assert_eq!(
            parse(&["diagnostics", "list", "10"]).unwrap(),
            Invocation::Diagnostics(vec!["list".to_owned(), "10".to_owned()])
        );
    }
}
