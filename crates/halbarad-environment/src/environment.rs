//! Resolved Halbarad environment and platform directory locations.

use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use directories::{BaseDirs, UserDirs};

/// Resolved Halbarad environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HalbaradEnvironment {
    pub directories: HalbaradDirectories,
}

impl HalbaradEnvironment {
    /// Read all Halbarad environment settings.
    pub fn from_env() -> Self {
        Self {
            directories: HalbaradDirectories::from_env(),
        }
    }
}

/// Resolved Halbarad directory locations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HalbaradDirectories {
    diagnostics_dir: Option<PathBuf>,
    home_dir: Option<PathBuf>,
    logs_dir: Option<PathBuf>,
}

impl HalbaradDirectories {
    /// Resolve paths from the process environment.
    pub fn from_env() -> Self {
        Self::from_lookup(|name| env::var_os(name))
    }

    fn from_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<OsString>,
    {
        Self {
            diagnostics_dir: resolve_diagnostics_dir(&lookup),
            home_dir: resolve_home_dir(&lookup),
            logs_dir: resolve_logs_dir(&lookup),
        }
    }

    /// The diagnostics directory, or `None` when diagnostics storage is disabled.
    pub fn diagnostics_dir(&self) -> Option<&Path> {
        self.diagnostics_dir.as_deref()
    }

    /// The durable app home directory.
    pub fn home_dir(&self) -> Option<&Path> {
        self.home_dir.as_deref()
    }

    /// The player-facing MUD logs directory.
    pub fn logs_dir(&self) -> Option<&Path> {
        self.logs_dir.as_deref()
    }

    /// The diagnostics database path.
    pub fn diagnostics_database_path(&self) -> Option<PathBuf> {
        self.diagnostics_file("halbarad-diagnostics.db")
    }

    /// The diagnostic tracing log path.
    pub fn diagnostics_log_path(&self) -> Option<PathBuf> {
        self.diagnostics_file("halbarad-diagnostics.log")
    }

    /// The auto-discovered user config path.
    pub fn config_path(&self) -> Option<PathBuf> {
        self.home_dir().map(|dir| dir.join("config.toml"))
    }

    fn diagnostics_file(&self, name: &str) -> Option<PathBuf> {
        self.diagnostics_dir.as_ref().map(|dir| dir.join(name))
    }
}

fn resolve_diagnostics_dir<F>(lookup: &F) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<OsString>,
{
    resolve_with_overrides(
        lookup,
        &[],
        if cfg!(unix) {
            Some("XDG_CACHE_HOME")
        } else {
            None
        },
        "halbarad",
        default_diagnostics_dir(),
    )
}

fn resolve_home_dir<F>(lookup: &F) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<OsString>,
{
    resolve_with_overrides(
        lookup,
        &["HALBARAD_HOME_DIR"],
        if cfg!(unix) {
            Some("XDG_DATA_HOME")
        } else {
            None
        },
        "halbarad",
        default_home_dir(),
    )
}

fn resolve_logs_dir<F>(lookup: &F) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<OsString>,
{
    resolve_with_overrides(
        lookup,
        &["HALBARAD_LOGS_DIR"],
        None,
        "",
        default_logs_dir(),
    )
}

#[derive(Debug, PartialEq, Eq)]
enum EnvPath {
    Unset,
    Path(PathBuf),
}

fn parse_env_path(value: Option<OsString>) -> EnvPath {
    let Some(value) = value else {
        return EnvPath::Unset;
    };
    let text = value.to_string_lossy();
    if text.trim().is_empty() {
        return EnvPath::Unset;
    }
    let path = PathBuf::from(value.as_os_str());
    if path.is_absolute() {
        EnvPath::Path(path)
    } else {
        EnvPath::Unset
    }
}

fn resolve_with_overrides<F>(
    lookup: &F,
    override_vars: &[&str],
    xdg_var: Option<&str>,
    xdg_child: &str,
    fallback: Option<PathBuf>,
) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<OsString>,
{
    for var in override_vars {
        if let EnvPath::Path(path) = parse_env_path(lookup(var)) {
            return Some(path);
        }
    }
    if let Some(var) = xdg_var
        && let EnvPath::Path(base) = parse_env_path(lookup(var))
    {
        return Some(base.join(xdg_child));
    }
    fallback
}

#[cfg(unix)]
fn default_diagnostics_dir() -> Option<PathBuf> {
    Some(BaseDirs::new()?.home_dir().join(".cache").join("halbarad"))
}

#[cfg(windows)]
fn default_diagnostics_dir() -> Option<PathBuf> {
    Some(
        BaseDirs::new()?
            .data_local_dir()
            .join("halbarad")
            .join("diagnostics"),
    )
}

#[cfg(not(any(unix, windows)))]
fn default_diagnostics_dir() -> Option<PathBuf> {
    Some(BaseDirs::new()?.cache_dir().join("halbarad"))
}

#[cfg(unix)]
fn default_home_dir() -> Option<PathBuf> {
    Some(BaseDirs::new()?.home_dir().join(".halbarad"))
}

#[cfg(windows)]
fn default_home_dir() -> Option<PathBuf> {
    Some(
        BaseDirs::new()?
            .data_local_dir()
            .join("halbarad")
            .join("data"),
    )
}

#[cfg(not(any(unix, windows)))]
fn default_home_dir() -> Option<PathBuf> {
    Some(BaseDirs::new()?.data_local_dir().join("halbarad"))
}

fn default_logs_dir() -> Option<PathBuf> {
    let documents = UserDirs::new()
        .and_then(|dirs| dirs.document_dir().map(Path::to_path_buf))
        .or_else(|| BaseDirs::new().map(|dirs| dirs.home_dir().join("Documents")))?;
    Some(documents.join("halbarad").join("logs"))
}


#[cfg(test)]
mod tests {
    use super::*;

    fn abs(name: &str) -> String {
        std::env::temp_dir()
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let entries: Vec<(String, OsString)> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), OsString::from(value)))
            .collect();
        move |name| {
            entries
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        }
    }

    #[test]
    fn config_path_lives_in_app_home() {
        let home = abs("halbarad-home");
        let directories =
            HalbaradDirectories::from_lookup(lookup(&[("HALBARAD_HOME_DIR", home.as_str())]));
        assert_eq!(
            directories.config_path(),
            Some(Path::new(&home).join("config.toml"))
        );
    }

    #[test]
    fn explicit_home_and_logs_directories_are_used() {
        let home = abs("halbarad-home");
        let logs = abs("halbarad-logs");
        let directories = HalbaradDirectories::from_lookup(lookup(&[
            ("HALBARAD_HOME_DIR", home.as_str()),
            ("HALBARAD_LOGS_DIR", logs.as_str()),
        ]));
        assert_eq!(directories.home_dir(), Some(Path::new(&home)));
        assert_eq!(directories.logs_dir(), Some(Path::new(&logs)));
    }

    #[test]
    fn relative_and_empty_paths_are_ignored() {
        for value in ["", "   ", "relative/path"] {
            assert_eq!(
                parse_env_path(Some(OsString::from(value))),
                EnvPath::Unset,
                "value={value:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn xdg_cache_home_is_used_when_set_and_absolute() {
        let cache = abs("cache");
        let fallback = Some(PathBuf::from(abs("fallback")));
        let resolved = resolve_with_overrides(
            &lookup(&[("XDG_CACHE_HOME", cache.as_str())]),
            &[],
            Some("XDG_CACHE_HOME"),
            "halbarad",
            fallback.clone(),
        );
        assert_eq!(resolved, Some(Path::new(&cache).join("halbarad")));

        let relative = resolve_with_overrides(
            &lookup(&[("XDG_CACHE_HOME", "relative/cache")]),
            &[],
            Some("XDG_CACHE_HOME"),
            "halbarad",
            fallback.clone(),
        );
        assert_eq!(relative, fallback);
    }

    #[cfg(unix)]
    #[test]
    fn xdg_data_home_resolves_the_home_directory() {
        let data = abs("data");
        let directories =
            HalbaradDirectories::from_lookup(lookup(&[("XDG_DATA_HOME", data.as_str())]));
        let expected = Path::new(&data).join("halbarad");
        assert_eq!(directories.home_dir(), Some(expected.as_path()));
    }

    #[test]
    fn logs_override_precedes_the_documents_fallback() {
        let logs = abs("logs");
        let fallback = Some(Path::new(&abs("documents")).join("halbarad").join("logs"));
        let override_path = resolve_with_overrides(
            &lookup(&[("HALBARAD_LOGS_DIR", logs.as_str())]),
            &["HALBARAD_LOGS_DIR"],
            None,
            "",
            fallback.clone(),
        );
        assert_eq!(override_path, Some(PathBuf::from(&logs)));

        let relative = resolve_with_overrides(
            &lookup(&[("HALBARAD_LOGS_DIR", "relative/logs")]),
            &["HALBARAD_LOGS_DIR"],
            None,
            "",
            fallback.clone(),
        );
        assert_eq!(relative, fallback);
    }
}
