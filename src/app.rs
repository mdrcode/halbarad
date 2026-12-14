//! Application supervisor: owns the transport, engine, and shell lifecycle.

mod actions;
mod commands;
mod connection;
mod scripts;
mod session;
mod supervisor;

use std::path::PathBuf;

use halbarad::{ScriptedEngine, SessionEngine};

pub(crate) use supervisor::run;

pub(super) type AppEngine = ScriptedEngine<SessionEngine>;

pub(super) enum ShellOutcome {
    Quit,
    ReloadConfig(Option<PathBuf>),
    Connect(String),
    Disconnect,
}

#[cfg(test)]
mod tests {
    use halbarad::ShellConfig;

    use crate::help;

    #[test]
    fn shell_config_does_not_advertise_demo_commands() {
        let mut config = ShellConfig::default();
        help::apply(&mut config);
        assert!(!config.banner.contains("stream"));
        assert!(!config.help.iter().any(|line| line.contains("stream")));
        assert!(
            !config
                .completions
                .iter()
                .any(|command| command == "stream" || command == "/stream")
        );
    }
}
