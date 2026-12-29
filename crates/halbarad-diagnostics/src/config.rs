use std::path::{Path, PathBuf};
use std::time::Duration;

use halbarad_config::DiagnosticsConfig;
use halbarad_environment::HalbaradDirectories;

const DATABASE_FILE: &str = "halbarad-diagnostics.db";
const LOG_FILE: &str = "halbarad-diagnostics.log";

/// Resolved diagnostics paths for the current process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticsPaths {
    pub database_url: String,
    pub log_path: PathBuf,
}

impl DiagnosticsPaths {
    /// Resolve diagnostics leaves under `directory`.
    pub fn from_directory(directory: impl AsRef<Path>) -> Self {
        let directory = directory.as_ref();
        Self {
            database_url: database_url_for_path(&directory.join(DATABASE_FILE)),
            log_path: directory.join(LOG_FILE),
        }
    }

    /// Resolve paths from user config and platform directories.
    pub fn resolve(config: &DiagnosticsConfig, directories: &HalbaradDirectories) -> Option<Self> {
        if !config.enabled {
            return None;
        }
        let directory = config
            .directory
            .clone()
            .or_else(|| directories.diagnostics_dir().map(Path::to_path_buf))?;
        Some(Self::from_directory(directory))
    }
}

/// Resolved diagnostics runtime configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticsOptions {
    pub enabled: bool,
    pub database_url: String,
    /// Bounded writer queue; overflow disables journaling for the session.
    pub max_queue_events: usize,
    pub retention_max_age: Duration,
    pub retention_max_sessions: usize,
    pub prune_on_startup: bool,
}

impl Default for DiagnosticsOptions {
    fn default() -> Self {
        let config = DiagnosticsConfig::default();
        Self {
            enabled: true,
            database_url: "sqlite::memory:".to_owned(),
            max_queue_events: config.max_queue_events,
            retention_max_age: Duration::from_secs(config.retention_days.saturating_mul(86_400)),
            retention_max_sessions: config.retention_sessions,
            prune_on_startup: config.prune_on_startup,
        }
    }
}

impl DiagnosticsOptions {
    pub fn from_config(config: &DiagnosticsConfig, paths: Option<&DiagnosticsPaths>) -> Self {
        Self {
            enabled: config.enabled && paths.is_some(),
            database_url: paths.map_or_else(
                || "sqlite::memory:".to_owned(),
                |paths| paths.database_url.clone(),
            ),
            max_queue_events: config.max_queue_events,
            retention_max_age: Duration::from_secs(config.retention_days.saturating_mul(86_400)),
            retention_max_sessions: config.retention_sessions,
            prune_on_startup: config.prune_on_startup,
        }
    }

    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }
}

pub(crate) fn database_url_for_path(path: &Path) -> String {
    format!("sqlite://{}?mode=rwc", path.display())
}

pub(crate) fn database_path(url: &str) -> Option<PathBuf> {
    let path = url.strip_prefix("sqlite://")?;
    let path = path.split('?').next().unwrap_or(path);
    if path.is_empty() || path == ":memory:" {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sqlite_url_path() {
        assert_eq!(
            database_path("sqlite:///tmp/halbarad-diagnostics.db?mode=rwc"),
            Some(PathBuf::from("/tmp/halbarad-diagnostics.db"))
        );
        assert_eq!(database_path("sqlite::memory:"), None);
    }

    #[test]
    fn disabled_config_is_disabled() {
        assert!(!DiagnosticsOptions::disabled().enabled);
    }
}
