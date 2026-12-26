use std::path::PathBuf;

pub(super) enum ShellOutcome {
    Quit,
    ShowConfig,
    LoadConfig(PathBuf),
    Connect(String),
    Disconnect,
    ConnectionLost,
    Packages(String),
    Reset,
}
