use std::path::{Path, PathBuf};

use halbarad_environment::HalbaradEnvironment;
use std::time::Duration;

/// Protocol journal toggles. Raw wire journaling is deferred.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalConfig {
    pub logical: bool,
}

impl Default for JournalConfig {
    fn default() -> Self {
        Self { logical: true }
    }
}

/// Bounded writer queue. Overflow disables journaling for the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueConfig {
    pub max_events: usize,
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            max_events: 100_000,
        }
    }
}

/// Whole-session retention policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetentionConfig {
    pub max_age: Duration,
    pub max_sessions: usize,
    pub prune_on_startup: bool,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            max_age: Duration::from_secs(30 * 24 * 60 * 60),
            max_sessions: 512,
            prune_on_startup: true,
        }
    }
}

/// Diagnostics configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticsConfig {
    pub enabled: bool,
    pub database_url: String,
    pub journal: JournalConfig,
    pub queue: QueueConfig,
    pub retention: RetentionConfig,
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
        let defaults = RetentionConfig::default();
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
            journal: JournalConfig::default(),
            queue: QueueConfig::default(),
            retention: RetentionConfig {
                max_age: environment.retention_days.map_or(defaults.max_age, |days| {
                    Duration::from_secs(days.saturating_mul(86_400))
                }),
                max_sessions: environment
                    .retention_sessions
                    .map_or(defaults.max_sessions, |sessions| {
                        usize::try_from(sessions).unwrap_or(usize::MAX)
                    }),
                ..defaults
            },
        }
    }

    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    pub fn is_journaling(&self) -> bool {
        self.enabled && self.journal.logical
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
    fn disabled_config_does_not_journal() {
        assert!(!DiagnosticsConfig::disabled().is_journaling());
    }
}
