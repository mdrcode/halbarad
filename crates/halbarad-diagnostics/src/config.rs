use std::path::{Path, PathBuf};
use std::time::Duration;

use halbarad_config::DiagnosticsConfig;
use halbarad_environment::{HalbaradDirectories, SqliteStorage};

const DATABASE_FILE: &str = "halbarad-diagnostics.db";
const LOG_FILE: &str = "halbarad-diagnostics.log";

/// Resolved diagnostics runtime configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticsOptions {
    pub storage: SqliteStorage,
    pub log_path: Option<PathBuf>,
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
            storage: SqliteStorage::InMemory,
            log_path: None,
            max_queue_events: config.max_queue_events,
            retention_max_age: Duration::from_secs(config.retention_days.saturating_mul(86_400)),
            retention_max_sessions: config.retention_sessions,
            prune_on_startup: config.prune_on_startup,
        }
    }
}

impl DiagnosticsOptions {
    pub fn from_directory(directory: impl AsRef<Path>) -> Self {
        let directory = directory.as_ref();
        Self {
            storage: SqliteStorage::File(directory.join(DATABASE_FILE)),
            log_path: Some(directory.join(LOG_FILE)),
            ..Self::default()
        }
    }

    pub fn from_config(config: &DiagnosticsConfig, directories: &HalbaradDirectories) -> Self {
        let mut options = Self {
            storage: SqliteStorage::Disabled,
            log_path: None,
            max_queue_events: config.max_queue_events,
            retention_max_age: Duration::from_secs(config.retention_days.saturating_mul(86_400)),
            retention_max_sessions: config.retention_sessions,
            prune_on_startup: config.prune_on_startup,
        };
        if config.enabled
            && let Some(directory) = config
                .directory
                .clone()
                .or_else(|| directories.diagnostics_dir().map(Path::to_path_buf))
        {
            options.storage = SqliteStorage::File(directory.join(DATABASE_FILE));
            options.log_path = Some(directory.join(LOG_FILE));
        }
        options
    }

    pub fn disabled() -> Self {
        Self {
            storage: SqliteStorage::Disabled,
            ..Self::default()
        }
    }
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
        assert_eq!(
            DiagnosticsOptions::disabled().storage,
            SqliteStorage::Disabled
        );
    }
}
