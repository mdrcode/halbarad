use std::error::Error;

use halbarad::SessionEngine;
use halbarad::TelnetConnection;
use halbarad::demo::{DemoEngine, InMemoryConnection};
use halbarad::{ShellConfig, TerminalShell};
use halbarad_diagnostics::DiagnosticsConfig;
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
}

fn main() -> Result<(), Box<dyn Error>> {
    let _telemetry = telemetry::init()?;
    telemetry::install_panic_hook();
    match std::env::args().nth(1) {
        None => {
            let mut shell = TerminalShell::<InMemoryConnection, DemoEngine>::with_config(
                "in-memory",
                shell_config(true),
            );
            shell.run(DemoEngine::new(), InMemoryConnection::new())
        }
        Some(endpoint) => {
            let endpoint = endpoint.strip_prefix("telnet://").unwrap_or(&endpoint);
            let mut shell = TerminalShell::<TelnetConnection, SessionEngine>::with_config(
                endpoint,
                shell_config(false),
            )
            .with_diagnostics(DiagnosticsConfig::from_env());
            shell.run(SessionEngine::new(), TelnetConnection::new())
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
    }
}
