//! Platform paths and directory environment for Halbarad.
//!
//! This crate is the only place that reads `HALBARAD_STATE_DIR` or uses the
//! `directories` crate.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;

/// Resolved Halbarad state locations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HalbaradDirectories {
    state_dir: Option<PathBuf>,
}

impl HalbaradDirectories {
    /// Resolve paths from the process environment.
    pub fn from_env() -> Self {
        Self::from_state_dir(env::var_os("HALBARAD_STATE_DIR"))
    }

    /// The state directory, or `None` when state storage is disabled.
    pub fn state_dir(&self) -> Option<&Path> {
        self.state_dir.as_deref()
    }

    /// The diagnostics database path.
    pub fn database_path(&self) -> Option<PathBuf> {
        self.state_file("halbarad.db")
    }

    /// The tracing log path.
    pub fn log_path(&self) -> Option<PathBuf> {
        self.state_file("halbarad.log")
    }

    fn state_file(&self, name: impl AsRef<Path>) -> Option<PathBuf> {
        self.state_dir.as_ref().map(|dir| dir.join(name))
    }

    fn from_state_dir(value: Option<OsString>) -> Self {
        let state_dir = match value {
            None => default_state_dir(),
            Some(value) => match value.to_string_lossy().trim().to_ascii_lowercase().as_str() {
                "" => default_state_dir(),
                "0" | "false" | "off" | "no" => None,
                _ => Some(PathBuf::from(value)),
            },
        };
        Self { state_dir }
    }
}

fn default_state_dir() -> Option<PathBuf> {
    ProjectDirs::from("", "", "halbarad").map(|dirs| {
        dirs.state_dir()
            .unwrap_or_else(|| dirs.data_dir())
            .to_path_buf()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_path_is_used_for_both_files() {
        let directories = HalbaradDirectories::from_state_dir(Some("/tmp/halbarad".into()));
        assert_eq!(directories.state_dir(), Some(Path::new("/tmp/halbarad")));
        assert_eq!(
            directories.database_path(),
            Some(PathBuf::from("/tmp/halbarad/halbarad.db"))
        );
        assert_eq!(
            directories.log_path(),
            Some(PathBuf::from("/tmp/halbarad/halbarad.log"))
        );
    }

    #[test]
    fn zero_disables_state() {
        let directories = HalbaradDirectories::from_state_dir(Some("0".into()));
        assert!(directories.state_dir().is_none());
        assert!(directories.database_path().is_none());
        assert!(directories.log_path().is_none());
    }

    #[test]
    fn empty_value_uses_the_default() {
        assert!(
            HalbaradDirectories::from_state_dir(Some("".into()))
                .state_dir()
                .is_some()
        );
    }
}
