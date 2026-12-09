use std::error::Error;

use halbarad::SessionEngine;
use halbarad::TelnetConnection;
use halbarad::demo::{DemoEngine, InMemoryConnection};
use halbarad::{ShellConfig, TerminalShell};
use halbarad_renderer::{DockChrome, RuleChrome};

mod telemetry;

fn shell_config() -> ShellConfig {
    ShellConfig {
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
        banner: "Halbarad shell\nConnection: {endpoint}\nType /stream [count], /prompt-echo; F1 help; Ctrl-C quits.\n".to_owned(),
        help: {
            let mut help = vec![
                "\x1b[1mKey bindings\x1b[0m".to_owned(),
                "Enter           submit; blank line; /stream [count]".to_owned(),
            ];
            help.extend(halbarad::local_command_help());
            help.extend(
                [
                    "Shift/Alt-Enter newline; Ctrl-J newline",
                    "Shift-arrows    extend selection",
                    "Shift-Home/End  extend selection",
                    "Left/Right      move cursor",
                    "Ctrl-Left/Right move by word",
                    "Home/End Ctrl-A/E line start/end",
                    "Backspace/Delete delete before/at cursor",
                    "Ctrl-W/U/K      delete word/start/end",
                    "Ctrl-Z/Y        undo/redo",
                    "Up/Down Ctrl-P/N input history",
                    "Tab             empty: history; else complete",
                    "PageUp/PageDown scroll this pane",
                    "F1              close help",
                    "Ctrl-C          quit",
                    "Paste           bracketed paste",
                    "Stream chunks settle into native scrollback.",
                ]
                .into_iter()
                .map(str::to_owned),
            );
            help
        },
        ..ShellConfig::default()
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let _telemetry = telemetry::init()?;
    telemetry::install_panic_hook();
    match std::env::args().nth(1) {
        None => {
            let mut shell = TerminalShell::<InMemoryConnection, DemoEngine>::with_config(
                "in-memory",
                shell_config(),
            );
            shell.run(DemoEngine::new(), InMemoryConnection::new())
        }
        Some(endpoint) => {
            let endpoint = endpoint.strip_prefix("telnet://").unwrap_or(&endpoint);
            let mut shell = TerminalShell::<TelnetConnection, SessionEngine>::with_config(
                endpoint,
                shell_config(),
            );
            shell.run(SessionEngine::new(), TelnetConnection::new())
        }
    }
}
