use std::path::{Path, PathBuf};

use halbarad_environment::HalbaradEnvironment;
use std::time::Duration;

const DEFAULT_MAX_QUEUE_EVENTS: usize = 100_000;
const DEFAULT_RETENTION_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const DEFAULT_RETENTION_MAX_SESSIONS: usize = 512;

/// Diagnostics configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticsConfig {
    pub enabled: bool,
    pub database_url: String,
    /// Bounded writer queue; overflow disables journaling for the session.
    pub max_queue_events: usize,
    pub retention_max_age: Duration,
    pub retention_max_sessions: usize,
    pub prune_on_startup: bool,
}

impl Default for DiagnosticsConfig {
    fn default() -> Self {
        Self::from_environment(&HalbaradEnvironment::from_env())
    }
}

impl DiagnosticsConfig {
    /// Build configuration from environment overrides.
    ///
    /// `HALBARAD_DIAGNOSTICS=0` disables diagnostics. `HALBARAD_DIAGNOSTICS_DIR`
    /// selects the diagnostics directory for the database and log.
    pub fn from_env() -> Self {
        Self::from_environment(&HalbaradEnvironment::from_env())
    }

    fn from_environment(environment: &HalbaradEnvironment) -> Self {
        Self {
            enabled: environment.diagnostics_enabled.unwrap_or(true)
                && environment.directories.diagnostics_dir().is_some(),
            database_url: environment
                .directories
                .diagnostics_database_path()
                .map_or_else(
                    || "sqlite::memory:".to_owned(),
                    |path| database_url_for_path(&path),
                ),
            max_queue_events: DEFAULT_MAX_QUEUE_EVENTS,
            retention_max_age: environment
                .retention_days
                .map_or(DEFAULT_RETENTION_MAX_AGE, |days| {
                    Duration::from_secs(days.saturating_mul(86_400))
                }),
            retention_max_sessions: environment
                .retention_sessions
                .map_or(DEFAULT_RETENTION_MAX_SESSIONS, |sessions| {
                    usize::try_from(sessions).unwrap_or(usize::MAX)
                }),
            prune_on_startup: true,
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
        assert!(!DiagnosticsConfig::disabled().enabled);
    }
}
