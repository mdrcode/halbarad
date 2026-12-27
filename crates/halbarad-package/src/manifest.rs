use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::{ContextExt, Result, err};
use crate::path::validate_relative_path;

pub const MANIFEST_FILE: &str = "halbarad-package.toml";
const MAX_MANIFEST_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageManifest {
    pub schema: i64,
    pub scripts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageScript {
    pub name: String,
    pub path: PathBuf,
}

pub fn parse_manifest(text: &str) -> Result<PackageManifest> {
    let value: toml::Value =
        toml::from_str(text).map_err(|error| err(format!("parse {MANIFEST_FILE}: {error}")))?;
    let table = value
        .as_table()
        .ok_or_else(|| err(format!("{MANIFEST_FILE} must be a table")))?;
    let schema = table
        .get("schema")
        .ok_or_else(|| {
            err(format!(
                "{MANIFEST_FILE} is missing required field `schema`"
            ))
        })?
        .as_integer()
        .ok_or_else(|| err(format!("{MANIFEST_FILE}: `schema` must be an integer")))?;
    if !matches!(schema, 1 | 2) {
        return Err(err(format!(
            "unsupported {MANIFEST_FILE} schema {schema} (expected 1 or 2)"
        )));
    }
    let required = if schema == 1 { "entry" } else { "scripts" };
    for key in table.keys() {
        if key != "schema" && key != required {
            return Err(err(format!("unknown field in {MANIFEST_FILE}: {key}")));
        }
    }
    let scripts = if schema == 1 {
        let entry = table
            .get("entry")
            .ok_or_else(|| err(format!("{MANIFEST_FILE} is missing required field `entry`")))?
            .as_str()
            .ok_or_else(|| err(format!("{MANIFEST_FILE}: `entry` must be a string")))?
            .to_owned();
        validate_relative_path(&entry)?;
        vec![entry]
    } else {
        let values = table
            .get("scripts")
            .ok_or_else(|| {
                err(format!(
                    "{MANIFEST_FILE} is missing required field `scripts`"
                ))
            })?
            .as_array()
            .ok_or_else(|| err(format!("{MANIFEST_FILE}: `scripts` must be an array")))?;
        if values.is_empty() {
            return Err(err(format!("{MANIFEST_FILE}: `scripts` must not be empty")));
        }
        let mut scripts = Vec::with_capacity(values.len());
        let mut seen = HashSet::new();
        for value in values {
            let script = value
                .as_str()
                .ok_or_else(|| {
                    err(format!(
                        "{MANIFEST_FILE}: `scripts` entries must be strings"
                    ))
                })?
                .to_owned();
            validate_relative_path(&script)?;
            if !seen.insert(script.clone()) {
                return Err(err(format!(
                    "{MANIFEST_FILE}: duplicate script entry: {script}"
                )));
            }
            scripts.push(script);
        }
        scripts
    };
    Ok(PackageManifest { schema, scripts })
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
