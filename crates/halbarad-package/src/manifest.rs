use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use halbarad_shell::ShellConfig;

use crate::error::{ContextExt, Result, err};
use crate::path::validate_relative_path;

pub const MANIFEST_FILE: &str = "halbarad-package.toml";
const MAX_MANIFEST_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct PackageManifest {
    pub scripts: Vec<String>,
    pub gmcp_modules: Option<Vec<String>>,
    pub shell: Option<toml::Table>,
}

impl PackageManifest {
    pub fn settings(&self) -> PackageSettings {
        PackageSettings {
            gmcp_modules: self.gmcp_modules.clone(),
            shell: self.shell.clone(),
        }
    }
}

/// MUD-specific settings contributed by a package.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PackageSettings {
    pub gmcp_modules: Option<Vec<String>>,
    pub shell: Option<toml::Table>,
}

impl PackageSettings {
    pub fn gmcp_modules(&self) -> Option<&[String]> {
        self.gmcp_modules.as_deref()
    }

    pub fn apply_shell(&self, config: &mut ShellConfig) -> std::result::Result<(), String> {
        if let Some(shell) = &self.shell {
            config.apply_table(shell)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageScript {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestDocument {
    schema: i64,
    scripts: Vec<String>,
    #[serde(default)]
    gmcp: Option<GmcpDocument>,
    #[serde(default)]
    shell: Option<toml::Table>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GmcpDocument {
    #[serde(default)]
    modules: Option<Vec<String>>,
}

pub fn parse_manifest(text: &str) -> Result<PackageManifest> {
    let document: ManifestDocument =
        toml::from_str(text).map_err(|error| err(format!("parse {MANIFEST_FILE}: {error}")))?;
    if document.schema != 1 {
        return Err(err(format!(
            "unsupported {MANIFEST_FILE} schema {} (expected 1)",
            document.schema
        )));
    }
    if document.scripts.is_empty() {
        return Err(err(format!("{MANIFEST_FILE}: `scripts` must not be empty")));
    }
    let mut scripts = Vec::with_capacity(document.scripts.len());
    let mut seen = HashSet::new();
    for script in document.scripts {
        validate_relative_path(&script)?;
        if !seen.insert(script.clone()) {
            return Err(err(format!(
                "{MANIFEST_FILE}: duplicate script entry: {script}"
            )));
        }
        scripts.push(script);
    }
    if let Some(shell) = &document.shell {
        let unknown = ShellConfig::unknown_table_keys(shell);
        if !unknown.is_empty() {
            return Err(err(format!(
                "{MANIFEST_FILE}: unknown shell key(s): {}",
                unknown.join(", ")
            )));
        }
        ShellConfig::default()
            .apply_table(shell)
            .map_err(|error| err(format!("{MANIFEST_FILE}: shell: {error}")))?;
    }
    Ok(PackageManifest {
        scripts,
        gmcp_modules: document.gmcp.and_then(|gmcp| gmcp.modules),
        shell: document.shell,
    })
}

pub fn read_manifest(root: &Path) -> Result<(PackageManifest, Vec<PackageScript>)> {
    let root_canonical = root
        .canonicalize()
        .context(|| format!("resolve package directory {}", root.display()))?;
    if !root_canonical.is_dir() {
        return Err(err(format!(
            "package path is not a directory: {}",
            root.display()
        )));
    }
    let manifest_path = root_canonical.join(MANIFEST_FILE);
    let manifest_canonical = checked_root_file(&root_canonical, &manifest_path, MANIFEST_FILE)?;
    let file = fs::File::open(&manifest_canonical)
        .context(|| format!("open {}", manifest_canonical.display()))?;
    let mut bytes = Vec::new();
    file.take((MAX_MANIFEST_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .context(|| format!("read {}", manifest_canonical.display()))?;
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(err(format!(
            "{MANIFEST_FILE} exceeds maximum size of {MAX_MANIFEST_BYTES} bytes"
        )));
    }
    let text = String::from_utf8(bytes)
        .map_err(|error| err(format!("{MANIFEST_FILE} is not valid UTF-8: {error}")))?;
    let manifest = parse_manifest(&text)?;
    let mut scripts = Vec::with_capacity(manifest.scripts.len());
    let mut seen = HashSet::new();
    for name in &manifest.scripts {
        let script_path = root_canonical.join(validate_relative_path(name)?);
        let canonical = checked_root_file(&root_canonical, &script_path, name)?;
        if !seen.insert(canonical.clone()) {
            return Err(err(format!(
                "{MANIFEST_FILE}: script entries resolve to the same file: {name}"
            )));
        }
        scripts.push(PackageScript {
            name: name.clone(),
            path: canonical,
        });
    }
    Ok((manifest, scripts))
}

fn checked_root_file(root: &Path, path: &Path, label: &str) -> Result<PathBuf> {
    let canonical = path
        .canonicalize()
        .context(|| format!("resolve package file {label}"))?;
    if !canonical.starts_with(root) {
        return Err(err(format!("package file escapes package root: {label}")));
    }
    let metadata = fs::metadata(&canonical).context(|| format!("inspect package file {label}"))?;
    if !metadata.is_file() {
        return Err(err(format!("package file is not a regular file: {label}")));
    }
    Ok(canonical)
}
