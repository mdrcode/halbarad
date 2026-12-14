use std::path::PathBuf;

pub(super) enum ShellOutcome {
    Quit,
    ReloadConfig(Option<PathBuf>),
    Connect(String),
    Disconnect,
}
