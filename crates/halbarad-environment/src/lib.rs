//! Platform paths and directory environment for Halbarad.
//!
//! This crate is the only place that reads Halbarad environment variables or
//! uses the `directories` crate.
//!
//! Three persistent locations are resolved:
//!
//! - [`HalbaradDirectories::diagnostics_dir`]: disposable diagnostics data and
//!   diagnostic logs; safe to delete.
//! - [`HalbaradDirectories::home_dir`]: durable app home for preferences,
//!   profiles, and input history.
//! - [`HalbaradDirectories::logs_dir`]: player-readable MUD logs.

use std::env;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use directories::{BaseDirs, UserDirs};

/// Create a storage directory and its parents, using private permissions for
/// newly created Unix directories (`0700`). Existing paths are left untouched.
pub fn create_private_dir_all(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Create an empty storage file if it does not exist, using private
/// permissions for newly created Unix files (`0600`). Existing files are left
/// untouched.
pub fn create_private_file(path: &Path) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// Open a storage file for appending, creating it with private Unix
/// permissions (`0600`) if needed. Existing files are left untouched.
pub fn open_private_append(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Expand a leading `~` path component using the process home directory.
pub fn expand_tilde(path: &Path) -> PathBuf {
    let home = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE"));
    expand_tilde_with_home(path, home)
}

fn expand_tilde_with_home(path: &Path, home: Option<OsString>) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~")
        && let Some(home) = home
    {
        let mut expanded = PathBuf::from(home);
        expanded.push(rest);
        return expanded;
    }
    path.to_path_buf()
}

/// Resolved Halbarad environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HalbaradEnvironment {
    pub directories: HalbaradDirectories,
    pub diagnostics_enabled: Option<bool>,
    pub retention_days: Option<u64>,
    pub retention_sessions: Option<u64>,
    pub rust_log: Option<OsString>,
}

impl HalbaradEnvironment {
    /// Read all Halbarad environment settings.
    pub fn from_env() -> Self {
        Self {
            directories: HalbaradDirectories::from_env(),
            diagnostics_enabled: env_bool("HALBARAD_DIAGNOSTICS"),
            retention_days: env_u64("HALBARAD_RETENTION_DAYS"),
            retention_sessions: env_u64("HALBARAD_RETENTION_SESSIONS"),
            rust_log: env::var_os("RUST_LOG"),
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
        &["HALBARAD_DIAGNOSTICS_DIR"],
        true,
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
        false,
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
        false,
        None,
        "",
        default_logs_dir(),
    )
}

#[derive(Debug, PartialEq, Eq)]
enum EnvPath {
    Unset,
    Disabled,
    Path(PathBuf),
}

fn parse_env_path(value: Option<OsString>, allow_disable: bool) -> EnvPath {
    let Some(value) = value else {
        return EnvPath::Unset;
    };
    let text = value.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return EnvPath::Unset;
    }
    if allow_disable
        && matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "0" | "false" | "off" | "no"
        )
    {
        return EnvPath::Disabled;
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
    allow_disable: bool,
    xdg_var: Option<&str>,
    xdg_child: &str,
    fallback: Option<PathBuf>,
) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<OsString>,
{
    for var in override_vars {
        match parse_env_path(lookup(var), allow_disable) {
            EnvPath::Path(path) => return Some(path),
            EnvPath::Disabled => return None,
            EnvPath::Unset => {}
        }
    }
    if let Some(var) = xdg_var
        && let EnvPath::Path(base) = parse_env_path(lookup(var), false)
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

fn env_bool(name: &str) -> Option<bool> {
    let value = env::var_os(name)?;
    let value = value.to_string_lossy();
    Some(!matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    ))
}

fn env_u64(name: &str) -> Option<u64> {
    env::var(name).ok()?.trim().parse().ok()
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
    fn tilde_expansion_uses_home_and_leaves_other_paths_alone() {
        let home = Path::new("/home/test");
        assert_eq!(
            expand_tilde_with_home(Path::new("~/pkg"), Some(OsString::from(home))),
            home.join("pkg")
        );
        assert_eq!(
            expand_tilde_with_home(Path::new("~"), Some(OsString::from(home))),
            home
        );
        assert_eq!(
            expand_tilde_with_home(Path::new("relative/pkg"), Some(OsString::from(home))),
            PathBuf::from("relative/pkg")
        );
        assert_eq!(
            expand_tilde_with_home(Path::new("~/pkg"), None),
            PathBuf::from("~/pkg")
        );
    }

    #[test]
    fn explicit_directories_are_used_for_diagnostics_files() {
        let diagnostics = abs("halbarad-diagnostics");
        let home = abs("halbarad-home");
        let logs = abs("halbarad-logs");
        let directories = HalbaradDirectories::from_lookup(lookup(&[
            ("HALBARAD_DIAGNOSTICS_DIR", diagnostics.as_str()),
            ("HALBARAD_HOME_DIR", home.as_str()),
            ("HALBARAD_LOGS_DIR", logs.as_str()),
        ]));
        let diagnostics_path = Path::new(&diagnostics);
        assert_eq!(directories.diagnostics_dir(), Some(diagnostics_path));
        assert_eq!(
            directories.diagnostics_database_path(),
            Some(diagnostics_path.join("halbarad-diagnostics.db"))
        );
        assert_eq!(
            directories.diagnostics_log_path(),
            Some(diagnostics_path.join("halbarad-diagnostics.log"))
        );
        assert_eq!(directories.home_dir(), Some(Path::new(&home)));
        assert_eq!(directories.logs_dir(), Some(Path::new(&logs)));
    }

    #[test]
    fn diagnostics_override_precedes_xdg() {
        let diagnostics = abs("diagnostics");
        let xdg = abs("xdg");
        let directories = HalbaradDirectories::from_lookup(lookup(&[
            ("HALBARAD_DIAGNOSTICS_DIR", diagnostics.as_str()),
            ("XDG_CACHE_HOME", xdg.as_str()),
        ]));
        assert_eq!(directories.diagnostics_dir(), Some(Path::new(&diagnostics)));
    }

    #[test]
    fn diagnostics_disable_values_return_none() {
        for value in ["0", "false", "off", "no", " OFF "] {
            let directories =
                HalbaradDirectories::from_lookup(lookup(&[("HALBARAD_DIAGNOSTICS_DIR", value)]));
            assert_eq!(directories.diagnostics_dir(), None, "value={value:?}");
            assert_eq!(directories.diagnostics_database_path(), None);
            assert_eq!(directories.diagnostics_log_path(), None);
        }
    }

    #[test]
    fn relative_and_empty_paths_are_ignored() {
        for value in ["", "   ", "relative/path"] {
            assert_eq!(
                parse_env_path(Some(OsString::from(value)), true),
                EnvPath::Unset,
                "value={value:?}"
            );
        }
        assert_eq!(
            parse_env_path(Some(OsString::from("0")), false),
            EnvPath::Unset
        );
    }

    #[cfg(unix)]
    #[test]
    fn xdg_cache_home_is_used_when_set_and_absolute() {
        let cache = abs("cache");
        let fallback = Some(PathBuf::from(abs("fallback")));
        let resolved = resolve_with_overrides(
            &lookup(&[("XDG_CACHE_HOME", cache.as_str())]),
            &["HALBARAD_DIAGNOSTICS_DIR"],
            true,
            Some("XDG_CACHE_HOME"),
            "halbarad",
            fallback.clone(),
        );
        assert_eq!(resolved, Some(Path::new(&cache).join("halbarad")));

        let relative = resolve_with_overrides(
            &lookup(&[("XDG_CACHE_HOME", "relative/cache")]),
            &["HALBARAD_DIAGNOSTICS_DIR"],
            true,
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
            false,
            None,
            "",
            fallback.clone(),
        );
        assert_eq!(override_path, Some(PathBuf::from(&logs)));

        let relative = resolve_with_overrides(
            &lookup(&[("HALBARAD_LOGS_DIR", "relative/logs")]),
            &["HALBARAD_LOGS_DIR"],
            false,
            None,
            "",
            fallback.clone(),
        );
        assert_eq!(relative, fallback);
    }
}
