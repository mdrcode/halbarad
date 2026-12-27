use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

/// Stable display identity for one script, used across warnings, errors,
/// `/scripts`, and package lifecycle notices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ScriptIdentity {
    package: Option<String>,
    path: PathBuf,
}

impl ScriptIdentity {
    pub(super) fn raw(path: impl Into<PathBuf>) -> Self {
        Self {
            package: None,
            path: path.into(),
        }
    }

    pub(super) fn package(alias: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Self {
            package: Some(alias.into()),
            path: path.into(),
        }
    }

    pub(super) fn for_loaded_path(path: &Path, runtime: &PackageRuntimeState) -> Self {
        match runtime.owner_for_path(path) {
            Some((alias, _)) => Self::package(alias, path),
            None => Self::raw(path),
        }
    }
}

impl fmt::Display for ScriptIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.package {
            Some(alias) => write!(f, "{alias} ({})", self.path.display()),
            None => write!(f, "{}", self.path.display()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LoadedScript {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PackageLoadState<'a> {
    NotLoaded,
    Loaded(&'a [LoadedScript]),
    Failed(&'a str),
}

/// Runtime load state per package alias, separate from registry membership.
#[derive(Debug, Default)]
pub(super) struct PackageRuntimeState {
    loaded: BTreeMap<String, Vec<LoadedScript>>,
    failures: BTreeMap<String, String>,
}

impl PackageRuntimeState {
    pub(super) fn state(&self, alias: &str) -> PackageLoadState<'_> {
        if let Some(scripts) = self.loaded.get(alias) {
            PackageLoadState::Loaded(scripts)
        } else if let Some(reason) = self.failures.get(alias) {
            PackageLoadState::Failed(reason)
        } else {
            PackageLoadState::NotLoaded
        }
    }

    pub(super) fn loaded(&self, alias: &str) -> Option<&[LoadedScript]> {
        self.loaded.get(alias).map(Vec::as_slice)
    }

    pub(super) fn is_loaded(&self, alias: &str) -> bool {
        self.loaded.contains_key(alias)
    }

    pub(super) fn mark_loaded(&mut self, alias: String, scripts: Vec<LoadedScript>) {
        self.failures.remove(&alias);
        self.loaded.insert(alias, scripts);
    }

    pub(super) fn mark_failed(&mut self, alias: impl Into<String>, reason: impl Into<String>) {
        let alias = alias.into();
        self.loaded.remove(&alias);
        self.failures.insert(alias, reason.into());
    }

    pub(super) fn clear(&mut self, alias: &str) {
        self.loaded.remove(alias);
        self.failures.remove(alias);
    }

    pub(super) fn clear_all(&mut self) {
        self.loaded.clear();
        self.failures.clear();
    }

    pub(super) fn owner_for_path(&self, path: &Path) -> Option<(&str, &LoadedScript)> {
        self.loaded.iter().find_map(|(alias, scripts)| {
            scripts
                .iter()
                .find(|script| script.path == path)
                .map(|script| (alias.as_str(), script))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_identity_is_raw_path_or_package_alias_and_path() {
        assert_eq!(
            ScriptIdentity::raw("/tmp/raw.luau").to_string(),
            "/tmp/raw.luau"
        );
        assert_eq!(
            ScriptIdentity::package("dev", "/tmp/dev/main.luau").to_string(),
            "dev (/tmp/dev/main.luau)"
        );
    }

    #[test]
    fn package_runtime_state_tracks_loaded_and_failed_separately() {
        let mut runtime = PackageRuntimeState::default();
        assert_eq!(runtime.state("dev"), PackageLoadState::NotLoaded);

        runtime.mark_failed("dev", "script already loaded: /tmp/main.luau");
        assert_eq!(
            runtime.state("dev"),
            PackageLoadState::Failed("script already loaded: /tmp/main.luau")
        );
        assert!(!runtime.is_loaded("dev"));

        let scripts = vec![LoadedScript {
            name: "main.luau".to_owned(),
            path: PathBuf::from("/tmp/dev/main.luau"),
        }];
        runtime.mark_loaded("dev".to_owned(), scripts);
        assert!(matches!(
            runtime.state("dev"),
            PackageLoadState::Loaded(loaded) if loaded.len() == 1
        ));
        assert_eq!(
            runtime
                .owner_for_path(Path::new("/tmp/dev/main.luau"))
                .map(|(alias, _)| alias),
            Some("dev")
        );

        runtime.clear_all();
        assert_eq!(runtime.state("dev"), PackageLoadState::NotLoaded);
    }
}
