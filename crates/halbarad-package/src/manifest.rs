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
    pub entry: String,
}

pub fn parse_manifest(text: &str) -> Result<PackageManifest> {
    let value: toml::Value =
        toml::from_str(text).map_err(|error| err(format!("parse {MANIFEST_FILE}: {error}")))?;
    let table = value
        .as_table()
        .ok_or_else(|| err(format!("{MANIFEST_FILE} must be a table")))?;
    for key in table.keys() {
        match key.as_str() {
            "schema" | "entry" => {}
            other => {
                return Err(err(format!("unknown field in {MANIFEST_FILE}: {other}")));
            }
        }
    }
    let schema = table
        .get("schema")
        .ok_or_else(|| {
            err(format!(
                "{MANIFEST_FILE} is missing required field `schema`"
            ))
        })?
        .as_integer()
        .ok_or_else(|| err(format!("{MANIFEST_FILE}: `schema` must be an integer")))?;
    if schema != 1 {
        return Err(err(format!(
            "unsupported {MANIFEST_FILE} schema {schema} (expected 1)"
        )));
    }
    let entry = table
        .get("entry")
        .ok_or_else(|| err(format!("{MANIFEST_FILE} is missing required field `entry`")))?
        .as_str()
        .ok_or_else(|| err(format!("{MANIFEST_FILE}: `entry` must be a string")))?
        .to_owned();
    validate_relative_path(&entry)?;
    Ok(PackageManifest { schema, entry })
}

pub fn read_manifest(root: &Path) -> Result<(PackageManifest, PathBuf)> {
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
    let entry_path = root_canonical.join(validate_relative_path(&manifest.entry)?);
    let entry_canonical = checked_root_file(&root_canonical, &entry_path, &manifest.entry)?;
    Ok((manifest, entry_canonical))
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
