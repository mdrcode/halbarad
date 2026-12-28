use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub fn package_identity(alias: &str, path: &Path) -> String {
    format!("{alias} ({})", path.display())
}

pub fn script_identity(path: &Path, states: &PackageLoadStates) -> String {
    match states.owner_for_path(path) {
        Some((alias, _)) => package_identity(alias, path),
        None => path.display().to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedScript {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageLoadState<'a> {
    NotLoaded,
    Loaded(&'a [LoadedScript]),
    Failed(&'a str),
}

/// Load state per package alias, separate from registry membership.
#[derive(Debug, Default)]
pub struct PackageLoadStates {
    loaded: BTreeMap<String, Vec<LoadedScript>>,
    failures: BTreeMap<String, String>,
}

impl PackageLoadStates {
    pub fn state(&self, alias: &str) -> PackageLoadState<'_> {
        if let Some(scripts) = self.loaded.get(alias) {
            PackageLoadState::Loaded(scripts)
        } else if let Some(reason) = self.failures.get(alias) {
            PackageLoadState::Failed(reason)
        } else {
            PackageLoadState::NotLoaded
        }
    }

    pub fn loaded(&self, alias: &str) -> Option<&[LoadedScript]> {
        self.loaded.get(alias).map(Vec::as_slice)
    }

    pub fn is_loaded(&self, alias: &str) -> bool {
        self.loaded.contains_key(alias)
    }

    pub fn mark_loaded(&mut self, alias: String, scripts: Vec<LoadedScript>) {
        self.failures.remove(&alias);
        self.loaded.insert(alias, scripts);
    }

    pub fn mark_failed(&mut self, alias: impl Into<String>, reason: impl Into<String>) {
        let alias = alias.into();
        self.loaded.remove(&alias);
        self.failures.insert(alias, reason.into());
    }

    pub fn clear(&mut self, alias: &str) {
        self.loaded.remove(alias);
        self.failures.remove(alias);
    }

    pub fn clear_all(&mut self) {
        self.loaded.clear();
        self.failures.clear();
    }

    pub fn owner_for_path(&self, path: &Path) -> Option<(&str, &LoadedScript)> {
        self.loaded.iter().find_map(|(alias, scripts)| {
            scripts
                .iter()
                .find(|script| script.path == path)
                .map(|script| (alias.as_str(), script))
        })
    }

    pub(crate) fn owned_paths(&self) -> BTreeMap<PathBuf, String> {
        let mut owners = BTreeMap::new();
        for (alias, scripts) in &self.loaded {
            for script in scripts {
                owners.insert(script.path.clone(), alias.clone());
            }
        }
        owners
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_identity_is_raw_path_or_package_alias_and_path() {
        let states = PackageLoadStates::default();
        assert_eq!(
            script_identity(Path::new("/tmp/raw.luau"), &states),
            "/tmp/raw.luau"
        );
        assert_eq!(
            package_identity("dev", Path::new("/tmp/dev/main.luau")),
            "dev (/tmp/dev/main.luau)"
        );
    }

    #[test]
    fn package_load_states_track_loaded_and_failed_separately() {
        let mut states = PackageLoadStates::default();
        assert_eq!(states.state("dev"), PackageLoadState::NotLoaded);

        states.mark_failed("dev", "script already loaded: /tmp/main.luau");
        assert_eq!(
            states.state("dev"),
            PackageLoadState::Failed("script already loaded: /tmp/main.luau")
        );
        assert!(!states.is_loaded("dev"));

        let scripts = vec![LoadedScript {
            name: "main.luau".to_owned(),
            path: PathBuf::from("/tmp/dev/main.luau"),
        }];
        states.mark_loaded("dev".to_owned(), scripts);
        assert!(matches!(
            states.state("dev"),
            PackageLoadState::Loaded(loaded) if loaded.len() == 1
        ));
        assert_eq!(
            states
                .owner_for_path(Path::new("/tmp/dev/main.luau"))
                .map(|(alias, _)| alias),
            Some("dev")
        );

        states.clear_all();
        assert_eq!(states.state("dev"), PackageLoadState::NotLoaded);
    }
}
