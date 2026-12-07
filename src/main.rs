use std::error::Error;

use halbarad::SessionEngine;
use halbarad::demo::{DemoEngine, InMemoryConnection};
use halbarad::{ShellConfig, TerminalShell};
use halbarad::{TcpConnection, TelnetConnection};
use halbarad_renderer::DockChrome;

fn shell_config() -> ShellConfig {
    ShellConfig {
        prompt: "\x1b[36m\u{2234}\x1b[0m ".to_owned(),
        secret_prompt: "\x1b[35msecure \u{f023}\x1b[0m ".to_owned(),
        chrome: DockChrome {
            blank_before: false,
            left: "{prompt}".to_owned(),
            ..DockChrome::default()
        },
        banner: "Halbarad shell\nConnection: {endpoint}\nType /stream [count], /prompt-echo; F1 help; Ctrl-C quits.\n".to_owned(),
        help: vec![
            "\x1b[1mKey bindings\x1b[0m".to_owned(),
            "Enter           submit; blank line; /stream [count]".to_owned(),
            "/prompt-echo    inline|separate|off".to_owned(),
            "Shift/Alt-Enter newline; Ctrl-J newline".to_owned(),
            "Shift-arrows    extend selection".to_owned(),
            "Shift-Home/End  extend selection".to_owned(),
            "/password       masked secret input".to_owned(),
            "Left/Right      move cursor".to_owned(),
            "Ctrl-Left/Right move by word".to_owned(),
            "Home/End Ctrl-A/E line start/end".to_owned(),
            "Backspace/Delete delete before/at cursor".to_owned(),
            "Ctrl-W/U/K      delete word/start/end".to_owned(),
            "Ctrl-Z/Y        undo/redo".to_owned(),
            "Up/Down         input history".to_owned(),
            "PageUp/PageDown scroll this pane".to_owned(),
            "F1              close help".to_owned(),
            "Ctrl-C          quit".to_owned(),
            "Paste           bracketed paste".to_owned(),
            "Stream chunks settle into native scrollback.".to_owned(),        ],
        ..ShellConfig::default()
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    match std::env::args().nth(1) {
        None => {
            let mut shell = TerminalShell::<InMemoryConnection, DemoEngine>::with_config(
                "in-memory",
                shell_config(),
            );
            shell.run(DemoEngine::new(), InMemoryConnection::new())
        }
        Some(endpoint) => {
            if let Some(endpoint) = endpoint.strip_prefix("tcp://") {
                let mut shell = TerminalShell::<TcpConnection, SessionEngine>::with_config(
                    endpoint,
                    shell_config(),
                );
                shell.run(SessionEngine::new(), TcpConnection::new())
            } else {
                let endpoint = endpoint.strip_prefix("telnet://").unwrap_or(&endpoint);
                let mut shell = TerminalShell::<TelnetConnection, SessionEngine>::with_config(
                    endpoint,
                    shell_config(),
                );
                shell.run(SessionEngine::new(), TelnetConnection::new())
            }
        }
    }
}
