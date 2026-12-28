use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub fn package_identity(alias: &str, path: &Path) -> String {
    format!("{alias} ({})", path.display())
}

pub fn script_identity(path: &Path, alias: Option<&str>) -> String {
    match alias {
        Some(alias) => package_identity(alias, path),
        None => path.display().to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoadedScript {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageLoadState<'a> {
    NotLoaded,
    Loaded,
    Failed(&'a str),
}

/// Package load failures per alias, separate from registry membership and host
/// script records.
#[derive(Debug, Default)]
pub struct PackageLoadStates {
    failures: BTreeMap<String, String>,
}

impl PackageLoadStates {
    pub fn state(&self, alias: &str, loaded: bool) -> PackageLoadState<'_> {
        if let Some(reason) = self.failures.get(alias) {
            PackageLoadState::Failed(reason)
        } else if loaded {
            PackageLoadState::Loaded
        } else {
            PackageLoadState::NotLoaded
        }
    }

    pub fn mark_failed(&mut self, alias: impl Into<String>, reason: impl Into<String>) {
        self.failures.insert(alias.into(), reason.into());
    }

    pub fn clear(&mut self, alias: &str) {
        self.failures.remove(alias);
    }

    pub fn clear_all(&mut self) {
        self.failures.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_identity_is_raw_path_or_package_alias_and_path() {
        assert_eq!(
            script_identity(Path::new("/tmp/raw.luau"), None),
            "/tmp/raw.luau"
        );
        assert_eq!(
            script_identity(Path::new("/tmp/dev/main.luau"), Some("dev")),
            "dev (/tmp/dev/main.luau)"
        );
        assert_eq!(
            package_identity("dev", Path::new("/tmp/dev/main.luau")),
            "dev (/tmp/dev/main.luau)"
        );
    }

    #[test]
    fn package_load_states_track_errors_while_host_owns_loaded_scripts() {
        let mut states = PackageLoadStates::default();
        assert_eq!(states.state("dev", false), PackageLoadState::NotLoaded);
        assert_eq!(states.state("dev", true), PackageLoadState::Loaded);

        states.mark_failed("dev", "script already loaded: /tmp/main.luau");
        assert_eq!(
            states.state("dev", true),
            PackageLoadState::Failed("script already loaded: /tmp/main.luau")
        );
        states.clear_all();
        assert_eq!(states.state("dev", false), PackageLoadState::NotLoaded);
    }
}
