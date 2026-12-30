use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use halbarad_config::{ConfigNode, RuntimeConfig};

use crate::error::{ContextExt, Result, err};
use crate::path::validate_relative_path;

pub const MANIFEST_FILE: &str = "halbarad-package.toml";
const MAX_MANIFEST_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct PackageManifest {
    pub scripts: Vec<String>,
    pub gmcp_modules: Option<Vec<String>>,
    runtime: toml::Table,
}

impl PackageManifest {
    /// Merge this package's runtime settings into the runtime config.
    pub fn apply_to_runtime(&self, runtime: &mut RuntimeConfig) -> std::result::Result<(), String> {
        runtime.merge(&self.runtime)?;
        if let Some(modules) = &self.gmcp_modules {
            runtime.gmcp_modules = Some(modules.clone());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageScript {
    pub name: String,
    pub path: PathBuf,
}

struct PackageScriptsNode;

impl ConfigNode for PackageScriptsNode {
    type Value = Vec<String>;

    fn key() -> &'static str {
        "scripts"
    }

    fn default() -> Self::Value {
        Vec::new()
    }

    fn parse(
        value: &toml::Value,
        _source_path: Option<&Path>,
    ) -> std::result::Result<Self::Value, String> {
        value
            .as_array()
            .ok_or_else(|| "scripts must be an array".to_owned())?
            .iter()
            .map(|script| {
                script
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "scripts entries must be strings".to_owned())
            })
            .collect()
    }
}

struct GmcpModulesNode;

impl ConfigNode for GmcpModulesNode {
    type Value = Option<Vec<String>>;

    fn key() -> &'static str {
        "gmcp_modules"
    }

    fn default() -> Self::Value {
        None
    }

    fn parse(
        value: &toml::Value,
        _source_path: Option<&Path>,
    ) -> std::result::Result<Self::Value, String> {
        value
            .as_array()
            .ok_or_else(|| "gmcp_modules must be an array".to_owned())?
            .iter()
            .map(|module| {
                module
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "gmcp_modules entries must be strings".to_owned())
            })
            .collect::<std::result::Result<Vec<_>, _>>()
            .map(Some)
    }
}

pub fn parse_manifest(text: &str) -> Result<PackageManifest> {
    let mut runtime: toml::Table =
        toml::from_str(text).map_err(|error| err(format!("parse {MANIFEST_FILE}: {error}")))?;
    let declared_scripts = PackageScriptsNode::read(&runtime, None)
        .map_err(|error| err(format!("{MANIFEST_FILE}: {error}")))?;
    let gmcp_modules = GmcpModulesNode::read(&runtime, None)
        .map_err(|error| err(format!("{MANIFEST_FILE}: {error}")))?;
    if declared_scripts.is_empty() {
        return Err(err(format!("{MANIFEST_FILE}: `scripts` must not be empty")));
    }
    let mut scripts = Vec::with_capacity(declared_scripts.len());
    let mut seen = HashSet::new();
    for script in declared_scripts {
        validate_relative_path(&script)?;
        if !seen.insert(script.clone()) {
            return Err(err(format!(
                "{MANIFEST_FILE}: duplicate script entry: {script}"
            )));
        }
        scripts.push(script);
    }
    RuntimeConfig::default()
        .merge(&runtime)
        .map_err(|error| err(format!("{MANIFEST_FILE}: {error}")))?;
    runtime.remove(PackageScriptsNode::key());
    runtime.remove(GmcpModulesNode::key());
    Ok(PackageManifest {
        scripts,
        gmcp_modules,
        runtime,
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
