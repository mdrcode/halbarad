use std::error::Error;
use std::sync::Arc;

use halbarad::SessionEngine;
use halbarad::TelnetConnection;
use halbarad::demo::{DemoEngine, InMemoryConnection};
use halbarad::replay;
use halbarad::{MudConnection, ProtocolEmitter, ScriptedEngine, ShellConfig, TerminalShell};
use halbarad_diagnostics::{Diagnostics, DiagnosticsConfig};
use halbarad_renderer::{DockChrome, RuleChrome};

mod telemetry;

fn shell_config(demo: bool) -> ShellConfig {
    let mut config = ShellConfig {
        input_leader: "\x1b[36m\u{276f}\x1b[0m ".to_owned(),
        secret_leader: "\x1b[35m\u{f023}\x1b[0m ".to_owned(),
        chrome: DockChrome {
            blank_before: true,
            top: RuleChrome {
                fill: String::new(),
                left: "{prompt}".to_owned(),
                ..RuleChrome::default()
            },
            ..DockChrome::default()
        },
        ..ShellConfig::default()
    };

    if demo {
        config.banner = "Halbarad shell\nConnection: {endpoint}\nType /stream [count], /prompt-echo; F1 help; Ctrl-C quits.\n".to_owned();
        if let Some(line) = config
            .help
            .iter_mut()
            .find(|line| line.starts_with("Enter"))
        {
            *line = "Enter           submit; blank line; /stream [count]".to_owned();
        }
        config
            .help
            .push("Stream chunks settle into native scrollback.".to_owned());
        config.completions.push("/stream".to_owned());
    } else {
        config.banner =
            "Halbarad shell\nConnection: {endpoint}\nType /prompt-echo; F1 help; Ctrl-C quits.\n"
                .to_owned();
    }

    config
        .help
        .extend(ScriptedEngine::<DemoEngine>::command_help());
    config
        .completions
        .extend(ScriptedEngine::<DemoEngine>::command_names().map(str::to_owned));
    config
}

fn scripted<E>(engine: E) -> Result<ScriptedEngine<E>, Box<dyn Error>> {
    ScriptedEngine::new(engine)
        .map_err(|error| Box::new(std::io::Error::other(error.to_string())) as Box<dyn Error>)
}

fn main() -> Result<(), Box<dyn Error>> {
    let _telemetry = telemetry::init()?;
    telemetry::install_panic_hook();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("session") => {
            runtime
                .block_on(replay::run(&args[2..]))
                .map_err(|error| -> Box<dyn Error> {
                    Box::new(std::io::Error::other(error.to_string()))
                })
        }
        None => {
            let mut shell =
                TerminalShell::<InMemoryConnection, ScriptedEngine<DemoEngine>>::with_config(
                    "in-memory",
                    shell_config(true),
                );
            shell.run_on(
                &runtime,
                scripted(DemoEngine::new())?,
                InMemoryConnection::new(),
            )
        }
        Some(endpoint) => {
            let endpoint = endpoint.strip_prefix("telnet://").unwrap_or(endpoint);
            let diagnostics = match Diagnostics::start(DiagnosticsConfig::from_env()) {
                Ok(diagnostics) => Some(diagnostics),
                Err(error) => {
                    tracing::error!(error = %error, "diagnostics disabled");
                    None
                }
            };
            let mut connection = TelnetConnection::new();
            if let Some(diagnostics) = &diagnostics
                && diagnostics.is_enabled()
            {
                let emitter: Arc<dyn ProtocolEmitter> = Arc::new(diagnostics.logical_journal());
                connection.set_protocol_emitter(Some(emitter));
            }

            let mut shell =
                TerminalShell::<TelnetConnection, ScriptedEngine<SessionEngine>>::with_config(
                    endpoint,
                    shell_config(false),
                );
            let result = shell.run_on(&runtime, scripted(SessionEngine::new())?, connection);
            if let Some(diagnostics) = diagnostics {
                runtime.block_on(diagnostics.shutdown());
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_config_advertises_stream() {
        let config = shell_config(true);
        assert!(config.banner.contains("/stream"));
        assert!(config.help.iter().any(|line| line.contains("/stream")));
        assert!(
            config
                .completions
                .iter()
                .any(|command| command == "/stream")
        );
        assert!(config.help.iter().any(|line| line.contains("/load")));
        assert!(config.completions.iter().any(|command| command == "/load"));
    }

    #[test]
    fn telnet_config_does_not_advertise_stream() {
        let config = shell_config(false);
        assert!(!config.banner.contains("/stream"));
        assert!(!config.help.iter().any(|line| line.contains("/stream")));
        assert!(
            !config
                .completions
                .iter()
                .any(|command| command == "/stream")
        );
        assert!(config.help.iter().any(|line| line.contains("/load")));
        assert!(config.completions.iter().any(|command| command == "/load"));
    }
}
