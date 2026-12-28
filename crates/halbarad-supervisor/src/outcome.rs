use std::path::PathBuf;

use super::config_commands::PreparedConfigLoadCommand;

pub(super) enum ShellOutcome {
    Quit,
    ShowConfig,
    LoadConfig(PathBuf),
    ConfigLoaded(PreparedConfigLoadCommand),
    Connect(String),
    Disconnect,
    ConnectionLost,
}
