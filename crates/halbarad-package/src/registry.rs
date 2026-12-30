use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use halbarad_config::ConfigNode;
use serde::{Deserialize, Serialize};

use crate::error::{ContextExt, Result, err};
use crate::source::{normalize_https_source, validate_alias, validate_commit};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct GitEntry {
    pub source: String,
    pub commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LocalEntry {
    pub path: PathBuf,
}

struct GitNode;

impl ConfigNode for GitNode {
    type Value = BTreeMap<String, GitEntry>;

    fn key() -> &'static str {
        "git"
    }

    fn default() -> Self::Value {
        BTreeMap::new()
    }

    fn parse(
        value: &toml::Value,
        _source_path: Option<&Path>,
    ) -> std::result::Result<Self::Value, String> {
        value
            .clone()
            .try_into()
            .map_err(|error: toml::de::Error| error.to_string())
    }
}

struct LocalNode;

impl ConfigNode for LocalNode {
    type Value = BTreeMap<String, LocalEntry>;

    fn key() -> &'static str {
        "local"
    }

    fn default() -> Self::Value {
        BTreeMap::new()
    }

    fn parse(
        value: &toml::Value,
        _source_path: Option<&Path>,
    ) -> std::result::Result<Self::Value, String> {
        value
            .clone()
            .try_into()
            .map_err(|error: toml::de::Error| error.to_string())
    }
}

#[derive(Serialize)]
struct RenderedRegistry<'a> {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    git: &'a BTreeMap<String, GitEntry>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    local: &'a BTreeMap<String, LocalEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Registry {
    pub git: BTreeMap<String, GitEntry>,
    pub local: BTreeMap<String, LocalEntry>,
}

impl Registry {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        let table: toml::Table =
            toml::from_str(text).map_err(|error| err(format!("parse packages.toml: {error}")))?;
        let git =
            GitNode::read(&table, None).map_err(|error| err(format!("packages.toml: {error}")))?;
        let local = LocalNode::read(&table, None)
            .map_err(|error| err(format!("packages.toml: {error}")))?;

        let mut registry = Registry::default();
        for (alias, entry) in git {
            validate_alias(&alias)?;
            let normalized = normalize_https_source(&entry.source)?;
            if normalized != entry.source {
                return Err(err(format!(
                    "packages.toml: git entry `{alias}` source is not canonical (expected {normalized})"
                )));
            }
            validate_commit(&entry.commit)?;
            registry.git.insert(alias, entry);
        }
        for (alias, entry) in local {
            validate_alias(&alias)?;
            if registry.git.contains_key(&alias) {
                return Err(err(format!(
                    "packages.toml: alias `{alias}` appears in both git and local sections"
                )));
            }
            if !entry.path.is_absolute() {
                return Err(err(format!(
                    "packages.toml: local entry `{alias}` path must be absolute"
                )));
            }
            registry.local.insert(alias, entry);
        }
        Ok(registry)
    }

    pub fn load(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|error| {
                err(format!(
                    "load packages registry {}: {error}",
                    path.display()
                ))
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(err(format!(
                "read packages registry {}: {error}",
                path.display()
            ))),
        }
    }

    pub fn render(&self) -> Result<String> {
        let document = RenderedRegistry {
            git: &self.git,
            local: &self.local,
        };
        let mut out = toml::to_string_pretty(&document)
            .map_err(|error| err(format!("render packages.toml: {error}")))?;
        if !out.ends_with('\n') {
            out.push('\n');
        }
        Ok(out)
    }

    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        for (alias, entry) in &self.local {
            if entry.path.to_str().is_none() {
                return Err(err(format!(
                    "local package `{alias}` path is not valid UTF-8 and cannot be stored in packages.toml"
                )));
            }
        }
        let parent = path
            .parent()
            .ok_or_else(|| err(format!("registry path has no parent: {}", path.display())))?;
        halbarad_config::create_private_dir_all(parent)
            .context(|| format!("create registry directory {}", parent.display()))?;
        let text = self.render()?;
        let temp_path = parent.join(format!(
            ".packages.toml.tmp.{}.{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let write_result = (|| -> Result<()> {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options
                .open(&temp_path)
                .context(|| format!("create temporary registry {}", temp_path.display()))?;
            file.write_all(text.as_bytes())
                .context(|| format!("write temporary registry {}", temp_path.display()))?;
            file.sync_all()
                .context(|| format!("sync temporary registry {}", temp_path.display()))?;
            drop(file);
            fs::rename(&temp_path, path)
                .context(|| format!("replace registry {}", path.display()))?;
            Ok(())
        })();
        if write_result.is_err() {
            let _ = fs::remove_file(&temp_path);
        }
        write_result
    }

    pub fn aliases(&self) -> Vec<String> {
        let mut aliases = self
            .git
            .keys()
            .chain(self.local.keys())
            .cloned()
            .collect::<Vec<_>>();
        aliases.sort();
        aliases
    }

    pub fn contains_alias(&self, alias: &str) -> bool {
        self.git.contains_key(alias) || self.local.contains_key(alias)
    }

    pub fn is_local(&self, alias: &str) -> bool {
        self.local.contains_key(alias)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const COMMIT_A: &str = "0123456789abcdef0123456789abcdef01234567";
    const COMMIT_B: &str = "fedcba9876543210fedcba9876543210fedcba98";

    #[test]
    fn registry_round_trips_and_ignores_unknown_fields() {
        let text = format!(
            "unknown = true\nschema = 99\n\n[git.\"acme/mume-tools\"]\nsource = \"https://example.test/acme/mume-tools\"\ncommit = \"{COMMIT_A}\"\n\n[local.\"dev\"]\npath = \"/tmp/dev\"\n"
        );
        let registry = Registry::parse(&text).expect("valid registry");
        assert_eq!(
            registry.git.get("acme/mume-tools").unwrap().commit,
            COMMIT_A
        );
        assert_eq!(
            registry.local.get("dev").unwrap().path,
            Path::new("/tmp/dev")
        );
        assert_eq!(
            Registry::parse(&registry.render().unwrap()).unwrap(),
            registry
        );
        assert!(
            Registry::parse(&format!(
                "\n[git.\"same\"]\nsource = \"https://example.test/a/b\"\ncommit = \"{COMMIT_A}\"\n\n[local.\"same\"]\npath = \"/tmp/same\"\n"
            ))
            .is_err()
        );
    }

    #[test]
    fn registry_save_atomic_replaces_existing_file() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("packages.toml");
        let first = Registry::parse(&format!(
            "schema = 1\n\n[git.\"one\"]\nsource = \"https://example.test/a/b\"\ncommit = \"{COMMIT_A}\"\n"
        ))
        .unwrap();
        first.save_atomic(&path).unwrap();

        let second = Registry::parse(&format!(
            "schema = 1\n\n[git.\"two\"]\nsource = \"https://example.test/c/d\"\ncommit = \"{COMMIT_B}\"\n"
        ))
        .unwrap();
        second.save_atomic(&path).unwrap();
        assert_eq!(Registry::load(&path).unwrap(), second);
    }
}
