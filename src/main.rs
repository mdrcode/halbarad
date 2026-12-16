use std::path::PathBuf;
use std::sync::Arc;

use halbarad_connection::ProtocolEmitter;
use halbarad_diagnostics::{Diagnostics, DiagnosticsConfig};
use halbarad_engine::TelnetEngine;
use halbarad_script::ScriptedEngine;
use halbarad_supervisor::{AppConnection, load_config, run_supervisor};

mod diagnostics;
mod telemetry;

#[derive(Debug, PartialEq, Eq)]
enum Invocation {
    Diagnostics(Vec<String>),
    Run(RunOptions),
}

#[derive(Debug, PartialEq, Eq)]
struct RunOptions {
    config_path: Option<PathBuf>,
    endpoint: Option<String>,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let _telemetry = telemetry::init()?;
    telemetry::install_panic_hook();

    match parse_args(std::env::args().skip(1))? {
        Invocation::Diagnostics(args) => diagnostics::run(&args).await?,
        Invocation::Run(options) => run(options).await?,
    }
    Ok(())
}

fn parse_args(args: impl IntoIterator<Item = String>) -> anyhow::Result<Invocation> {
    let mut args = args.into_iter().peekable();
    if args.peek().is_some_and(|arg| arg == "diagnostics") {
        args.next();
        return Ok(Invocation::Diagnostics(args.collect()));
    }

    let mut config_path = None;
    let mut endpoint = None;
    while let Some(arg) = args.next() {
        if arg == "--config" {
            config_path =
                Some(PathBuf::from(args.next().ok_or_else(|| {
                    anyhow::anyhow!("--config requires a path")
                })?));
        } else if endpoint.is_none() {
            endpoint = Some(arg);
        } else {
            anyhow::bail!("unexpected argument: {arg}");
        }
    }
    Ok(Invocation::Run(RunOptions {
        config_path,
        endpoint,
    }))
}

async fn run(options: RunOptions) -> anyhow::Result<()> {
    let (config, endpoint) =
        load_config(options.config_path, options.endpoint).map_err(boxed_error)?;

    if endpoint.is_none() && test_in_memory_fixture_enabled() {
        return run_supervisor(
            Some("in-memory".to_owned()),
            ScriptedEngine::new(TelnetEngine::new())?,
            AppConnection::in_memory(),
            config,
            None,
        )
        .await
        .map_err(boxed_error);
    }

    let Some(endpoint) = endpoint else {
        return run_supervisor(
            None,
            ScriptedEngine::new(TelnetEngine::new())?,
            AppConnection::disconnected(),
            config,
            None,
        )
        .await
        .map_err(boxed_error);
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

    let connection = AppConnection::telnet(config.telnet_connection());
    let result = run_supervisor(
        Some(endpoint),
        ScriptedEngine::new(TelnetEngine::new())?,
        connection,
        config,
        emitter,
    )
    .await;
    if let Some(diagnostics) = diagnostics {
        diagnostics.shutdown().await;
    }
    result.map_err(boxed_error)
}

fn boxed_error(error: Box<dyn std::error::Error + Send + Sync>) -> anyhow::Error {
    anyhow::Error::from_boxed(error)
}

fn test_in_memory_fixture_enabled() -> bool {
    std::env::var("HALBARAD_TEST_IN_MEMORY").ok().as_deref() == Some("1")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(values: &[&str]) -> anyhow::Result<Invocation> {
        parse_args(values.iter().map(|value| (*value).to_owned()))
    }

    #[test]
    fn parses_config_and_endpoint() {
        assert_eq!(
            parse(&["--config", "shell.toml", "host:1"]).unwrap(),
            Invocation::Run(RunOptions {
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
