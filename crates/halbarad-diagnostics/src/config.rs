use std::path::{Path, PathBuf};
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
            max_age: Duration::from_secs(7 * 24 * 60 * 60),
            max_sessions: 100,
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
        Self {
            enabled: state_dir().is_some(),
            database_url: default_database_url(),
            journal: JournalConfig::default(),
            queue: QueueConfig::default(),
            retention: RetentionConfig::default(),
        }
    }
}

impl DiagnosticsConfig {
    /// Build configuration from environment overrides.
    ///
    /// `HALBARAD_DIAGNOSTICS=0` disables diagnostics. `HALBARAD_STATE_DIR`
    /// selects the state directory for the database and log.
    pub fn from_env() -> Self {
        let mut config = Self::default();
        if let Some(value) = std::env::var_os("HALBARAD_DIAGNOSTICS") {
            let value = value.to_string_lossy();
            config.enabled = !matches!(value.trim(), "0" | "false" | "off" | "no");
        }
        if let Some(days) = env_u64("HALBARAD_RETENTION_DAYS") {
            config.retention.max_age = Duration::from_secs(days.saturating_mul(86_400));
        }
        if let Some(sessions) = env_u64("HALBARAD_RETENTION_SESSIONS") {
            config.retention.max_sessions = usize::try_from(sessions).unwrap_or(usize::MAX);
        }
        if state_dir().is_none() {
            config.enabled = false;
        }
        config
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

fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.trim().parse().ok()
}

/// Platform state directory, honoring `HALBARAD_STATE_DIR`.
///
/// `HALBARAD_STATE_DIR=<path>` overrides the directory. `0`, `false`, `off`,
/// and `no` return `None`, disabling state storage.
pub fn state_dir() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("HALBARAD_STATE_DIR") {
        let text = value.to_string_lossy();
        return match text.trim().to_ascii_lowercase().as_str() {
            "" => default_state_dir(),
            "0" | "false" | "off" | "no" => None,
            _ => Some(PathBuf::from(value)),
        };
    }
    default_state_dir()
}

fn default_state_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "halbarad").map(|dirs| {
        dirs.state_dir()
            .unwrap_or_else(|| dirs.data_dir())
            .to_path_buf()
    })
}

/// Platform data directory.
pub fn data_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "halbarad").map(|dirs| dirs.data_dir().to_path_buf())
}

pub(crate) fn default_database_url() -> String {
    let path = state_dir()
        .or_else(data_dir)
        .map(|dir| dir.join("halbarad.db"))
        .unwrap_or_else(|| PathBuf::from("halbarad.db"));
    database_url_for_path(&path)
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
            database_path("sqlite:///tmp/halbarad.db?mode=rwc"),
            Some(PathBuf::from("/tmp/halbarad.db"))
        );
        assert_eq!(database_path("sqlite::memory:"), None);
    }

    #[test]
    fn default_database_uses_a_platform_path() {
        assert!(default_database_url().ends_with("halbarad.db?mode=rwc"));
    }

    #[test]
    fn disabled_config_does_not_journal() {
        assert!(!DiagnosticsConfig::disabled().is_journaling());
    }
}
