use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{ContextExt, Result, err};
use crate::source::{normalize_https_source, validate_alias, validate_commit};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitEntry {
    pub source: String,
    pub commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEntry {
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registry {
    pub git: BTreeMap<String, GitEntry>,
    pub local: BTreeMap<String, LocalEntry>,
}

impl Registry {
    pub fn parse(text: &str) -> Result<Self> {
        let value: toml::Value =
            toml::from_str(text).map_err(|error| err(format!("parse packages.toml: {error}")))?;
        let table = value
            .as_table()
            .ok_or_else(|| err("packages.toml must be a table"))?;
        for key in table.keys() {
            match key.as_str() {
                "schema" | "git" | "local" => {}
                other => {
                    return Err(err(format!("unknown field in packages.toml: {other}")));
                }
            }
        }
        let schema = table
            .get("schema")
            .ok_or_else(|| err("packages.toml is missing required field `schema`"))?
            .as_integer()
            .ok_or_else(|| err("packages.toml: `schema` must be an integer"))?;
        if schema != 1 {
            return Err(err(format!(
                "unsupported packages.toml schema {schema} (expected 1)"
            )));
        }

        let mut registry = Registry::default();
        if let Some(git_value) = table.get("git") {
            let git_table = git_value
                .as_table()
                .ok_or_else(|| err("packages.toml: `git` must be a table"))?;
            for (alias, entry_value) in git_table {
                validate_alias(alias)?;
                let entry_table = entry_value.as_table().ok_or_else(|| {
                    err(format!(
                        "packages.toml: git entry `{alias}` must be a table"
                    ))
                })?;
                for key in entry_table.keys() {
                    match key.as_str() {
                        "source" | "commit" => {}
                        other => {
                            return Err(err(format!(
                                "unknown field in packages.toml git entry `{alias}`: {other}"
                            )));
                        }
                    }
                }
                let source = entry_table
                    .get("source")
                    .ok_or_else(|| {
                        err(format!(
                            "packages.toml: git entry `{alias}` is missing `source`"
                        ))
                    })?
                    .as_str()
                    .ok_or_else(|| {
                        err(format!(
                            "packages.toml: git entry `{alias}` source must be a string"
                        ))
                    })?;
                let normalized = normalize_https_source(source)?;
                if normalized != source {
                    return Err(err(format!(
                        "packages.toml: git entry `{alias}` source is not canonical (expected {normalized})"
                    )));
                }
                let commit = entry_table
                    .get("commit")
                    .ok_or_else(|| {
                        err(format!(
                            "packages.toml: git entry `{alias}` is missing `commit`"
                        ))
                    })?
                    .as_str()
                    .ok_or_else(|| {
                        err(format!(
                            "packages.toml: git entry `{alias}` commit must be a string"
                        ))
                    })?;
                validate_commit(commit)?;
                registry.git.insert(
                    alias.clone(),
                    GitEntry {
                        source: source.to_owned(),
                        commit: commit.to_owned(),
                    },
                );
            }
        }
        if let Some(local_value) = table.get("local") {
            let local_table = local_value
                .as_table()
                .ok_or_else(|| err("packages.toml: `local` must be a table"))?;
            for (alias, entry_value) in local_table {
                validate_alias(alias)?;
                if registry.git.contains_key(alias) {
                    return Err(err(format!(
                        "packages.toml: alias `{alias}` appears in both git and local sections"
                    )));
                }
                let entry_table = entry_value.as_table().ok_or_else(|| {
                    err(format!(
                        "packages.toml: local entry `{alias}` must be a table"
                    ))
                })?;
                for key in entry_table.keys() {
                    if key != "path" {
                        return Err(err(format!(
                            "unknown field in packages.toml local entry `{alias}`: {key}"
                        )));
                    }
                }
                let path = entry_table
                    .get("path")
                    .ok_or_else(|| {
                        err(format!(
                            "packages.toml: local entry `{alias}` is missing `path`"
                        ))
                    })?
                    .as_str()
                    .ok_or_else(|| {
                        err(format!(
                            "packages.toml: local entry `{alias}` path must be a string"
                        ))
                    })?;
                let path = PathBuf::from(path);
                if !path.is_absolute() {
                    return Err(err(format!(
                        "packages.toml: local entry `{alias}` path must be absolute"
                    )));
                }
                registry.local.insert(alias.clone(), LocalEntry { path });
            }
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

    pub fn render(&self) -> String {
        let mut out = String::from("schema = 1\n");
        if !self.git.is_empty() {
            out.push('\n');
            for (alias, entry) in &self.git {
                out.push_str(&format!("[git.{}]\n", quote_toml(alias)));
                out.push_str(&format!("source = {}\n", quote_toml(&entry.source)));
                out.push_str(&format!("commit = {}\n\n", quote_toml(&entry.commit)));
            }
        }
        if !self.local.is_empty() {
            if self.git.is_empty() {
                out.push('\n');
            }
            for (alias, entry) in &self.local {
                out.push_str(&format!("[local.{}]\n", quote_toml(alias)));
                let path = entry.path.to_string_lossy();
                out.push_str(&format!("path = {}\n\n", quote_toml(&path)));
            }
        }
        while out.ends_with("\n\n") {
            out.pop();
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out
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
        halbarad_environment::create_private_dir_all(parent)
            .context(|| format!("create registry directory {}", parent.display()))?;
        let text = self.render();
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
            rename_replace(&temp_path, path)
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

fn rename_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(error) => {
            #[cfg(not(unix))]
            {
                if to.exists() {
                    fs::remove_file(to)?;
                    return fs::rename(from, to);
                }
            }
            Err(error)
        }
    }
}

fn quote_toml(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\u{0008}' => out.push_str("\\b"),
            '\u{0009}' => out.push_str("\\t"),
            '\u{000a}' => out.push_str("\\n"),
            '\u{000c}' => out.push_str("\\f"),
            '\u{000d}' => out.push_str("\\r"),
            c if c.is_control() => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
