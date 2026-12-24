use std::path::{Path, PathBuf};

use halbarad::config::{self, ConfigDocument};
use halbarad_diagnostics::{Diagnostics, DiagnosticsConfig};
use halbarad_shell::TerminalShell;
use halbarad_supervisor::Supervisor;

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
    let config_doc = match options.config_path {
        Some(path) => match ConfigDocument::from_file(&path) {
            Ok(config_doc) => config_doc,
            Err(error) => {
                tracing::error!(
                    path = %path.display(),
                    error = %format!("{error:#}"),
                    "config load failed"
                );
                return Err(error);
            }
        },
        None => ConfigDocument::default(),
    };
    let mut supervisor_config = config::make_supervisor_config(&config_doc);
    supervisor_config.endpoint = options.endpoint.or(supervisor_config.endpoint);

    let diagnostics = match Diagnostics::start(DiagnosticsConfig::from_env()) {
        Ok(diagnostics) => Some(diagnostics),
        Err(error) => {
            tracing::error!(error = %error, "diagnostics failed to start");
            None
        }
    };
    let journal = diagnostics.as_ref().and_then(Diagnostics::protocol_journal);

    let result = async {
        let supervisor = Supervisor::builder(supervisor_config)
            .with_config_loader(|path: &Path| {
                let config_doc = ConfigDocument::from_file(path)?;
                Ok(config::make_supervisor_config(&config_doc))
            })
            .with_journal(journal)
            .build()
            .await?;
        supervisor.run::<TerminalShell>().await
    }
    .await;

    if let Err(error) = &result {
        tracing::error!(error = %format!("{error:#}"), "application run failed");
    }
    if let Some(diagnostics) = diagnostics {
        diagnostics.shutdown().await;
    }
    result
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
