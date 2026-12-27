use std::path::PathBuf;

use halbarad_package::runtime::PackagePreparation;

pub(super) enum ShellOutcome {
    Quit,
    ShowConfig,
    LoadConfig(PathBuf),
    Connect(String),
    Disconnect,
    ConnectionLost,
    Packages(String),
    PackageResult(PackagePreparation),
    PackageFailure(String),
    Reset,
}
