use std::path::PathBuf;

pub(super) enum ShellOutcome {
    Quit,
    ShowConfig,
    LoadConfig(PathBuf),
    Reset,
    Connect(String),
    Disconnect,
    ConnectionLost,
}
