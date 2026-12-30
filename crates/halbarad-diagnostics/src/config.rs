use std::path::{Path, PathBuf};
use std::time::Duration;

use halbarad_config::{DiagnosticsConfig, HalbaradDirectories, SqliteStorage};

const DATABASE_FILE: &str = "halbarad-diagnostics.db";
const LOG_FILE: &str = "halbarad-diagnostics.log";

/// Resolved diagnostics runtime configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticsOptions {
    pub storage: SqliteStorage,
    pub log_path: Option<PathBuf>,
    /// Whether the runtime should write diagnostics data.
    pub writes_enabled: bool,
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
            writes_enabled: true,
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
        let directory = config
            .directory
            .clone()
            .or_else(|| directories.diagnostics_dir().map(Path::to_path_buf));
        let storage = directory
            .as_ref()
            .map(|directory| SqliteStorage::File(directory.join(DATABASE_FILE)))
            .unwrap_or(SqliteStorage::Disabled);
        let log_path = config
            .enabled
            .then(|| directory.as_ref().map(|directory| directory.join(LOG_FILE)))
            .flatten();
        Self {
            storage,
            log_path,
            writes_enabled: config.enabled,
            max_queue_events: config.max_queue_events,
            retention_max_age: Duration::from_secs(config.retention_days.saturating_mul(86_400)),
            retention_max_sessions: config.retention_sessions,
            prune_on_startup: config.prune_on_startup,
        }
    }

    pub fn disabled() -> Self {
        Self {
            storage: SqliteStorage::Disabled,
            writes_enabled: false,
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
        let disabled = DiagnosticsOptions::disabled();
        assert!(!disabled.writes_enabled);
        assert_eq!(disabled.storage, SqliteStorage::Disabled);
    }

    #[test]
    fn disabled_writes_still_resolve_configured_database_for_read_only_commands() {
        let directory = tempfile::tempdir().unwrap();
        let config = DiagnosticsConfig {
            enabled: false,
            directory: Some(directory.path().to_path_buf()),
            ..DiagnosticsConfig::default()
        };
        let options = DiagnosticsOptions::from_config(&config, &HalbaradDirectories::from_env());
        assert!(!options.writes_enabled);
        assert_eq!(options.log_path, None);
        assert_eq!(
            options.storage,
            SqliteStorage::File(directory.path().join(DATABASE_FILE))
        );
        assert_eq!(
            options.storage.read_write_url().as_deref(),
            Some(
                format!(
                    "sqlite://{}?mode=rwc",
                    directory.path().join(DATABASE_FILE).display()
                )
                .as_str()
            )
        );
    }
}
