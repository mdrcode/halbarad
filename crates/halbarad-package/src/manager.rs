use std::collections::{BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{ContextExt, Result, err};
use crate::git::{GitBackend, TreeEntry};
use crate::manifest::{PackageManifest, read_manifest};
use crate::path::validate_relative_path;
use crate::registry::{GitEntry, LocalEntry, Registry};
use crate::source::{
    derive_alias_from_local, derive_alias_from_source, normalize_https_source, source_id,
    validate_alias, validate_commit,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackagePaths {
    home: PathBuf,
}

impl PackagePaths {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn registry_path(&self) -> PathBuf {
        self.home.join("packages.toml")
    }

    pub fn packages_dir(&self) -> PathBuf {
        self.home.join("packages")
    }

    pub fn git_dir(&self) -> PathBuf {
        self.packages_dir().join("git")
    }

    pub fn store_dir(&self) -> PathBuf {
        self.packages_dir().join("store")
    }

    pub fn mirror_dir(&self, source: &str) -> PathBuf {
        self.git_dir().join(format!("{}.git", source_id(source)))
    }

    pub fn store_entry(&self, commit: &str) -> PathBuf {
        self.store_dir().join(commit)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageKind {
    Git { source: String, commit: String },
    Local { path: PathBuf },
}

impl PackageKind {
    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPackage {
    pub alias: String,
    pub kind: PackageKind,
    pub root: PathBuf,
    pub entry: PathBuf,
    pub manifest: PackageManifest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCheck {
    pub alias: String,
    pub current: String,
    pub latest: String,
    pub update_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateOutcome {
    pub alias: String,
    pub old_commit: String,
    pub new_commit: String,
    pub changed: bool,
    pub package: ResolvedPackage,
}

pub struct PackageManager {
    paths: PackagePaths,
    registry: Registry,
    git: Arc<dyn GitBackend>,
}

impl PackageManager {
    pub fn open(home: impl Into<PathBuf>, git: Arc<dyn GitBackend>) -> Result<Self> {
        let paths = PackagePaths::new(home);
        let registry = Registry::load(&paths.registry_path())?;
        Ok(Self {
            paths,
            registry,
            git,
        })
    }

    pub fn paths(&self) -> &PackagePaths {
        &self.paths
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn aliases(&self) -> Vec<String> {
        self.registry.aliases()
    }

    pub fn is_local(&self, alias: &str) -> bool {
        self.registry.is_local(alias)
    }

    pub fn has_alias(&self, alias: &str) -> bool {
        self.registry.contains_alias(alias)
    }

    pub fn resolve(&self, alias: &str) -> Result<ResolvedPackage> {
        if let Some(entry) = self.registry.git.get(alias) {
            let root = self.paths.store_entry(&entry.commit);
            if !root.is_dir() {
                return Err(err(format!(
                    "package files missing for `{alias}` at {}; {}",
                    root.display(),
                    store_recovery_guidance(alias)
                )));
            }
            let (manifest, entry_path) = read_manifest(&root).map_err(|error| {
                err(format!(
                    "package `{alias}` store is invalid: {error}; {}",
                    store_recovery_guidance(alias)
                ))
            })?;
            return Ok(ResolvedPackage {
                alias: alias.to_owned(),
                kind: PackageKind::Git {
                    source: entry.source.clone(),
                    commit: entry.commit.clone(),
                },
                root,
                entry: entry_path,
                manifest,
            });
        }
        if let Some(entry) = self.registry.local.get(alias) {
            let (manifest, entry_path) = read_manifest(&entry.path)
                .map_err(|error| err(format!("package `{alias}`: {error}")))?;
            return Ok(ResolvedPackage {
                alias: alias.to_owned(),
                kind: PackageKind::Local {
                    path: entry.path.clone(),
                },
                root: entry.path.clone(),
                entry: entry_path,
                manifest,
            });
        }
        Err(err(format!("package not found: {alias}")))
    }

    pub fn resolve_all(&self) -> Vec<(String, Result<ResolvedPackage>)> {
        self.aliases()
            .into_iter()
            .map(|alias| {
                let resolved = self.resolve(&alias);
                (alias, resolved)
            })
            .collect()
    }

    pub async fn add_git(
        &mut self,
        input_source: &str,
        alias: Option<&str>,
    ) -> Result<ResolvedPackage> {
        let source = normalize_https_source(input_source)?;
        let alias = match alias {
            Some(alias) => {
                validate_alias(alias)?;
                alias.to_owned()
            }
            None => derive_alias_from_source(&source)?,
        };
        if self.registry.contains_alias(&alias) {
            return Err(err(format!(
                "name conflicts; supply a distinct alias with as <alias>: {alias}"
            )));
        }
        self.git.check_version().await?;
        let commit = self.git.ls_remote_default_commit(&source).await?;
        validate_commit(&commit)?;
        let store = self.paths.store_entry(&commit);
        if store.exists() {
            if let Err(error) = read_manifest(&store) {
                tracing::warn!(
                    alias = %alias,
                    commit = commit,
                    target = %store.display(),
                    error = %error,
                    "removing invalid package store entry before install"
                );
                remove_store_entry(&store)?;
            }
        }
        if !store.is_dir() {
            let mirror = self.paths.mirror_dir(&source);
            self.git.fetch_commit(&source, &mirror, &commit).await?;
            self.materialize_commit(&mirror, &commit, &store).await?;
        }
        read_manifest(&store).map_err(|error| {
            err(format!(
                "package `{alias}` store is invalid: {error}; {}",
                store_recovery_guidance(&alias)
            ))
        })?;
        let mut registry = self.registry.clone();
        registry
            .git
            .insert(alias.clone(), GitEntry { source, commit });
        registry.save_atomic(&self.paths.registry_path())?;
        self.registry = registry;
        self.resolve(&alias)
    }

    pub fn add_local(&mut self, input_path: &Path, alias: Option<&str>) -> Result<ResolvedPackage> {
        let expanded = expand_tilde(input_path);
        let canonical = expanded
            .canonicalize()
            .context(|| format!("resolve local package path {}", expanded.display()))?;
        if !canonical.is_dir() {
            return Err(err(format!(
                "local package path is not a directory: {}",
                canonical.display()
            )));
        }
        let alias = match alias {
            Some(alias) => {
                validate_alias(alias)?;
                alias.to_owned()
            }
            None => derive_alias_from_local(&expanded)?,
        };
        if self.registry.contains_alias(&alias) {
            return Err(err(format!(
                "name conflicts; supply a distinct alias with as <alias>: {alias}"
            )));
        }
        canonical
            .to_str()
            .ok_or_else(|| err("local package path must be valid UTF-8"))?;
        read_manifest(&canonical).map_err(|error| err(format!("package `{alias}`: {error}")))?;
        let mut registry = self.registry.clone();
        registry
            .local
            .insert(alias.clone(), LocalEntry { path: canonical });
        registry.save_atomic(&self.paths.registry_path())?;
        self.registry = registry;
        self.resolve(&alias)
    }

    pub fn remove(&mut self, alias: &str) -> Result<()> {
        if !self.registry.contains_alias(alias) {
            return Err(err(format!("package not found: {alias}")));
        }
        let mut registry = self.registry.clone();
        registry.git.remove(alias);
        registry.local.remove(alias);
        registry.save_atomic(&self.paths.registry_path())?;
        self.registry = registry;
        Ok(())
    }

    pub async fn check_update(&self, alias: &str) -> Result<UpdateCheck> {
        let Some(entry) = self.registry.git.get(alias) else {
            if self.registry.local.contains_key(alias) {
                return Err(err(format!(
                    "local packages do not have remote update checks: {alias}"
                )));
            }
            return Err(err(format!("package not found: {alias}")));
        };
        self.git.check_version().await?;
        let latest = self.git.ls_remote_default_commit(&entry.source).await?;
        validate_commit(&latest)?;
        Ok(UpdateCheck {
            alias: alias.to_owned(),
            current: entry.commit.clone(),
            update_available: latest != entry.commit,
            latest,
        })
    }

    pub async fn update(&mut self, alias: &str) -> Result<UpdateOutcome> {
        let Some(entry) = self.registry.git.get(alias).cloned() else {
            if self.registry.local.contains_key(alias) {
                return Err(err(format!(
                    "local packages do not update from a remote: {alias}"
                )));
            }
            return Err(err(format!("package not found: {alias}")));
        };
        let current = self.resolve(alias)?;
        self.git.check_version().await?;
        let remote = self.git.ls_remote_default_commit(&entry.source).await?;
        validate_commit(&remote)?;
        if remote == entry.commit {
            return Ok(UpdateOutcome {
                alias: alias.to_owned(),
                old_commit: entry.commit.clone(),
                new_commit: remote,
                changed: false,
                package: current,
            });
        }
        let store = self.paths.store_entry(&remote);
        if !store.is_dir() {
            let mirror = self.paths.mirror_dir(&entry.source);
            self.git
                .fetch_commit(&entry.source, &mirror, &remote)
                .await?;
            self.materialize_commit(&mirror, &remote, &store).await?;
        }
        read_manifest(&store).map_err(|error| {
            err(format!(
                "package `{alias}` store is invalid: {error}; {}",
                store_recovery_guidance(alias)
            ))
        })?;
        let mut registry = self.registry.clone();
        let Some(target) = registry.git.get_mut(alias) else {
            return Err(err(format!("package not found: {alias}")));
        };
        target.commit = remote.clone();
        registry.save_atomic(&self.paths.registry_path())?;
        self.registry = registry;
        Ok(UpdateOutcome {
            alias: alias.to_owned(),
            old_commit: entry.commit,
            new_commit: remote,
            changed: true,
            package: self.resolve(alias)?,
        })
    }

    pub fn rollback_git_update(&mut self, alias: &str, old_commit: &str) -> Result<()> {
        validate_commit(old_commit)?;
        let Some(entry) = self.registry.git.get(alias) else {
            return Err(err(format!("package not found: {alias}")));
        };
        let root = self.paths.store_entry(old_commit);
        read_manifest(&root).map_err(|error| err(format!("package `{alias}`: {error}")))?;
        if entry.commit == old_commit {
            return Ok(());
        }
        let mut registry = self.registry.clone();
        registry
            .git
            .get_mut(alias)
            .expect("checked git entry")
            .commit = old_commit.to_owned();
        registry.save_atomic(&self.paths.registry_path())?;
        self.registry = registry;
        Ok(())
    }

    async fn materialize_commit(&self, mirror: &Path, commit: &str, target: &Path) -> Result<()> {
        let entries = self.git.list_tree(mirror, commit).await?;
        let validated = validate_tree_entries(&entries)?;
        let parent = target
            .parent()
            .ok_or_else(|| err(format!("store entry has no parent: {}", target.display())))?;
        halbarad_environment::create_private_dir_all(parent)
            .context(|| format!("create store directory {}", parent.display()))?;
        let temp = parent.join(format!(
            ".tmp-{}-{}-{}",
            &commit[..commit.len().min(12)],
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&temp)
            .context(|| format!("create temporary store directory {}", temp.display()))?;
        let result: Result<()> = async {
            for entry in validated {
                let data = self.git.read_blob(mirror, &entry.oid).await?;
                let path = temp.join(&entry.relative);
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)
                        .context(|| format!("create package directory {}", parent.display()))?;
                }
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                    .context(|| format!("create package file {}", path.display()))?;
                file.write_all(&data)
                    .context(|| format!("write package file {}", path.display()))?;
                file.sync_all()
                    .context(|| format!("sync package file {}", path.display()))?;
                drop(file);
                #[cfg(unix)]
                set_read_only(&path, entry.executable, &entry.relative)?;
            }
            read_manifest(&temp)
                .map_err(|error| err(format!("validate materialized package: {error}")))?;
            if target.exists() {
                fs::remove_dir_all(&temp)
                    .context(|| format!("remove temporary store directory {}", temp.display()))?;
                return Ok(());
            }
            match fs::rename(&temp, target) {
                Ok(()) => Ok(()),
                Err(error) if target.exists() => {
                    let _ = fs::remove_dir_all(&temp);
                    tracing::warn!(%error, target = %target.display(), "store target appeared during materialization");
                    Ok(())
                }
                Err(error) => Err(err(format!(
                    "move materialized package into store {}: {error}",
                    target.display()
                ))),
            }
        }
        .await;
        if result.is_err() {
            let _ = fs::remove_dir_all(&temp);
        }
        result
    }
}

struct ValidatedEntry {
    relative: PathBuf,
    oid: String,
    executable: bool,
}

fn validate_tree_entries(entries: &[TreeEntry]) -> Result<Vec<ValidatedEntry>> {
    let mut validated = Vec::with_capacity(entries.len());
    let mut files = BTreeSet::new();
    let mut directories = HashMap::new();
    for entry in entries {
        let executable = match entry.mode.as_str() {
            "100644" => false,
            "100755" => true,
            "120000" => {
                return Err(err(format!(
                    "package contains unsupported symlink: {}",
                    entry.path
                )));
            }
            "160000" => {
                return Err(err(format!(
                    "package contains unsupported submodule: {}",
                    entry.path
                )));
            }
            other => {
                return Err(err(format!(
                    "package contains unsupported file mode {other}: {}",
                    entry.path
                )));
            }
        };
        let relative = validate_relative_path(&entry.path)?;
        let lowered = entry.path.to_lowercase();
        if !files.insert(lowered) {
            return Err(err(format!(
                "package contains a case-insensitive path collision: {}",
                entry.path
            )));
        }
        let parts = entry.path.split('/').collect::<Vec<_>>();
        let mut original_prefix = String::new();
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            if !original_prefix.is_empty() {
                original_prefix.push('/');
            }
            original_prefix.push_str(part);
            let lowered_prefix = original_prefix.to_lowercase();
            match directories.get(&lowered_prefix) {
                Some(existing) if existing != &original_prefix => {
                    return Err(err(format!(
                        "package contains a case-insensitive directory collision: {original_prefix}"
                    )));
                }
                Some(_) => {}
                None => {
                    directories.insert(lowered_prefix, original_prefix.clone());
                }
            }
        }
        validate_commit(&entry.oid)?;
        validated.push(ValidatedEntry {
            relative,
            oid: entry.oid.clone(),
            executable,
        });
    }
    for entry in &validated {
        let lowered = entry.relative.to_string_lossy().to_lowercase();
        let parts = lowered.split('/').collect::<Vec<_>>();
        let mut prefix = String::new();
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            if files.contains(&prefix) {
                return Err(err(format!(
                    "package contains a file/directory path collision: {}",
                    entry.relative.display()
                )));
            }
        }
    }
    Ok(validated)
}

#[cfg(unix)]
fn set_read_only(path: &Path, executable: bool, relative: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if executable { 0o555 } else { 0o444 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .context(|| format!("mark package file read-only: {}", relative.display()))
}

fn store_recovery_guidance(alias: &str) -> String {
    format!(
        "run `/reset` if scripts are loaded, `/packages remove {alias}`, then reinstall the package"
    )
}

fn remove_store_entry(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => fs::remove_dir_all(path)
            .context(|| format!("remove invalid package store entry {}", path.display())),
        Ok(_) => fs::remove_file(path)
            .context(|| format!("remove invalid package store entry {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(err(format!(
            "inspect package store entry {}: {error}",
            path.display()
        ))),
    }
}

fn expand_tilde(path: &Path) -> PathBuf {
    if let Ok(rest) = path.strip_prefix("~") {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            let mut expanded = PathBuf::from(home);
            expanded.push(rest);
            return expanded;
        }
    }
    path.to_path_buf()
}
