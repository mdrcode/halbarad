use std::fs::{self, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{BoxError, ContextExt, Result, err};
use crate::git::GitBackend;
use crate::manifest::{PackageManifest, PackageScript, read_manifest};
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

    pub fn lock_path(&self) -> PathBuf {
        self.packages_dir().join(".lock")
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
    pub scripts: Vec<PackageScript>,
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

struct PackageLock {
    _file: fs::File,
}

pub(crate) struct PreparedAddGit {
    pub(crate) alias: String,
    pub(crate) source: String,
    pub(crate) commit: String,
    pub(crate) package: ResolvedPackage,
}

pub(crate) struct PreparedAddLocal {
    pub(crate) alias: String,
    pub(crate) path: PathBuf,
}

pub(crate) struct PreparedUpdate {
    pub(crate) outcome: UpdateOutcome,
}

#[derive(Clone)]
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

    fn acquire_lock(&self) -> Result<PackageLock> {
        let lock_path = self.paths.lock_path();
        if let Some(parent) = lock_path.parent() {
            halbarad_environment::create_private_dir_all(parent)
                .context(|| format!("create package state directory {}", parent.display()))?;
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(&lock_path)
            .context(|| format!("open package state lock {}", lock_path.display()))?;
        match file.try_lock() {
            Ok(()) => Ok(PackageLock { _file: file }),
            Err(TryLockError::WouldBlock) => Err(err(format!(
                "another Halbarad package operation is in progress; retry after it finishes (lock {})",
                lock_path.display()
            ))),
            Err(TryLockError::Error(error)) => Err(err(format!(
                "lock package state {}: {error}",
                lock_path.display()
            ))),
        }
    }

    fn begin_mutation(&mut self) -> Result<PackageLock> {
        let lock = self.acquire_lock()?;
        let on_disk = Registry::load(&self.paths.registry_path())?;
        if on_disk != self.registry {
            return Err(err(format!(
                "packages registry {} changed outside this Halbarad process; restart Halbarad and retry",
                self.paths.registry_path().display()
            )));
        }
        Ok(lock)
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
            let (manifest, scripts) =
                read_manifest(&root).map_err(|error| invalid_store_error(alias, &root, &error))?;
            return Ok(ResolvedPackage {
                alias: alias.to_owned(),
                kind: PackageKind::Git {
                    source: entry.source.clone(),
                    commit: entry.commit.clone(),
                },
                root,
                scripts,
                manifest,
            });
        }
        if let Some(entry) = self.registry.local.get(alias) {
            let (manifest, scripts) = read_manifest(&entry.path)
                .map_err(|error| err(format!("package `{alias}`: {error}")))?;
            return Ok(ResolvedPackage {
                alias: alias.to_owned(),
                kind: PackageKind::Local {
                    path: entry.path.clone(),
                },
                root: entry.path.clone(),
                scripts,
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
        let prepared = self.prepare_add_git(input_source, alias).await?;
        self.commit_add_git(prepared)
    }

    pub(crate) async fn prepare_add_git(
        &mut self,
        input_source: &str,
        alias: Option<&str>,
    ) -> Result<PreparedAddGit> {
        let source = normalize_https_source(input_source)?;
        let alias = match alias {
            Some(alias) => {
                validate_alias(alias)?;
                alias.to_owned()
            }
            None => derive_alias_from_source(&source)?,
        };
        let _lock = self.begin_mutation()?;
        if self.registry.contains_alias(&alias) {
            return Err(err(format!(
                "name conflicts; supply a distinct alias with as <alias>: {alias}"
            )));
        }
        self.git.check_version().await?;
        let commit = self.git.ls_remote_default_commit(&source).await?;
        validate_commit(&commit)?;
        let store = self.paths.store_entry(&commit);
        let (manifest, scripts) = self
            .ensure_store_entry(&alias, &source, &commit, &store)
            .await?;
        let package = ResolvedPackage {
            alias: alias.clone(),
            kind: PackageKind::Git {
                source: source.clone(),
                commit: commit.clone(),
            },
            root: store,
            scripts,
            manifest,
        };
        Ok(PreparedAddGit {
            alias,
            source,
            commit,
            package,
        })
    }

    pub(crate) fn commit_add_git(&mut self, prepared: PreparedAddGit) -> Result<ResolvedPackage> {
        let PreparedAddGit {
            alias,
            source,
            commit,
            package,
        } = prepared;
        let _lock = self.begin_mutation()?;
        if self.registry.contains_alias(&alias) {
            return Err(err(format!(
                "name conflicts; supply a distinct alias with as <alias>: {alias}"
            )));
        }
        let mut registry = self.registry.clone();
        registry.git.insert(alias, GitEntry { source, commit });
        registry.save_atomic(&self.paths.registry_path())?;
        self.registry = registry;
        Ok(package)
    }

    pub fn add_local(&mut self, input_path: &Path, alias: Option<&str>) -> Result<ResolvedPackage> {
        let prepared = self.prepare_add_local(input_path, alias)?;
        self.commit_add_local(prepared)
    }

    pub(crate) fn prepare_add_local(
        &self,
        input_path: &Path,
        alias: Option<&str>,
    ) -> Result<PreparedAddLocal> {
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
        canonical
            .to_str()
            .ok_or_else(|| err("local package path must be valid UTF-8"))?;
        read_manifest(&canonical).map_err(|error| err(format!("package `{alias}`: {error}")))?;
        Ok(PreparedAddLocal {
            alias,
            path: canonical,
        })
    }

    pub(crate) fn commit_add_local(
        &mut self,
        prepared: PreparedAddLocal,
    ) -> Result<ResolvedPackage> {
        let PreparedAddLocal { alias, path } = prepared;
        let _lock = self.begin_mutation()?;
        if self.registry.contains_alias(&alias) {
            return Err(err(format!(
                "name conflicts; supply a distinct alias with as <alias>: {alias}"
            )));
        }
        let (manifest, scripts) =
            read_manifest(&path).map_err(|error| err(format!("package `{alias}`: {error}")))?;
        let mut registry = self.registry.clone();
        registry
            .local
            .insert(alias.clone(), LocalEntry { path: path.clone() });
        registry.save_atomic(&self.paths.registry_path())?;
        self.registry = registry;
        Ok(ResolvedPackage {
            alias,
            kind: PackageKind::Local { path: path.clone() },
            root: path,
            scripts,
            manifest,
        })
    }

    pub fn remove(&mut self, alias: &str) -> Result<()> {
        let _lock = self.begin_mutation()?;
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
        let prepared = self.prepare_update(alias).await?;
        self.commit_update(prepared)
    }

    pub(crate) async fn prepare_update(&mut self, alias: &str) -> Result<PreparedUpdate> {
        let _lock = self.begin_mutation()?;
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
            return Ok(PreparedUpdate {
                outcome: UpdateOutcome {
                    alias: alias.to_owned(),
                    old_commit: entry.commit,
                    new_commit: remote,
                    changed: false,
                    package: current,
                },
            });
        }
        let store = self.paths.store_entry(&remote);
        let (manifest, scripts) = self
            .ensure_store_entry(alias, &entry.source, &remote, &store)
            .await?;
        let package = ResolvedPackage {
            alias: alias.to_owned(),
            kind: PackageKind::Git {
                source: entry.source,
                commit: remote.clone(),
            },
            root: store,
            scripts,
            manifest,
        };
        Ok(PreparedUpdate {
            outcome: UpdateOutcome {
                alias: alias.to_owned(),
                old_commit: entry.commit,
                new_commit: remote,
                changed: true,
                package,
            },
        })
    }

    pub(crate) fn commit_update(&mut self, prepared: PreparedUpdate) -> Result<UpdateOutcome> {
        let _lock = self.begin_mutation()?;
        let outcome = prepared.outcome;
        let Some(entry) = self.registry.git.get(&outcome.alias) else {
            if self.registry.local.contains_key(&outcome.alias) {
                return Err(err(format!(
                    "local packages do not update from a remote: {}",
                    outcome.alias
                )));
            }
            return Err(err(format!("package not found: {}", outcome.alias)));
        };
        if entry.commit != outcome.old_commit {
            return Err(err(format!(
                "packages registry {} changed while updating `{}`; restart Halbarad and retry",
                self.paths.registry_path().display(),
                outcome.alias
            )));
        }
        if outcome.changed {
            let mut registry = self.registry.clone();
            registry
                .git
                .get_mut(&outcome.alias)
                .expect("checked git entry")
                .commit = outcome.new_commit.clone();
            registry.save_atomic(&self.paths.registry_path())?;
            self.registry = registry;
        }
        Ok(outcome)
    }

    pub fn rollback_git_update(&mut self, alias: &str, old_commit: &str) -> Result<()> {
        let _lock = self.begin_mutation()?;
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

    async fn ensure_store_entry(
        &self,
        alias: &str,
        source: &str,
        commit: &str,
        store: &Path,
    ) -> Result<(PackageManifest, Vec<PackageScript>)> {
        if store.exists() {
            return read_manifest(store).map_err(|error| invalid_store_error(alias, store, &error));
        }
        let mirror = self.paths.mirror_dir(source);
        self.git.fetch_commit(source, &mirror, commit).await?;
        self.materialize_commit(&mirror, commit, store).await?;
        read_manifest(store).map_err(|error| invalid_store_error(alias, store, &error))
    }

    async fn materialize_commit(&self, mirror: &Path, commit: &str, target: &Path) -> Result<()> {
        validate_commit(commit)?;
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
            self.git.checkout_commit(mirror, commit, &temp).await?;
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

fn store_recovery_guidance(alias: &str) -> String {
    format!(
        "run `/reset` if scripts are loaded, `/packages remove {alias}`, then reinstall the package"
    )
}

fn invalid_store_error(alias: &str, root: &Path, error: impl std::fmt::Display) -> BoxError {
    err(format!(
        "package `{alias}` store is invalid: {error}; delete the invalid store entry {} (run `/reset` if scripts are loaded, `/packages remove {alias}` if installed), then reinstall the package",
        root.display()
    ))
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
