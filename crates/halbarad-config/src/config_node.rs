//! Top-level TOML node abstraction and shared field parsers.

use std::path::{Path, PathBuf};

/// One recognized top-level key in a Halbarad TOML config document.
///
/// [`ConfigNode::parse`] builds a complete node value from one TOML node and is
/// atomic.
pub trait ConfigNode: Sized {
    type Value;

    fn key() -> &'static str;
    fn default() -> Self::Value;
    fn parse(value: &toml::Value, source_path: Option<&Path>) -> Result<Self::Value, String>;

    fn read(table: &toml::Table, source_path: Option<&Path>) -> Result<Self::Value, String> {
        match table.get(Self::key()) {
            Some(value) => Self::parse(value, source_path),
            None => Ok(Self::default()),
        }
    }
}

/// A config node that also parses into an explicit typed override.
///
/// Partial runtime nodes use this to distinguish "not specified" from a value
/// equal to the default. [`ConfigNodeOverrides::parse_overrides`] validates the
/// whole node before any override is exposed; [`ConfigNodeOverrides::apply_overrides`]
/// applies a validated override without failing.
pub(crate) trait ConfigNodeOverrides: ConfigNode {
    type Overrides;

    fn parse_overrides(
        value: &toml::Value,
        source_path: Option<&Path>,
    ) -> Result<Self::Overrides, String>;

    fn apply_overrides(target: &mut Self::Value, overrides: &Self::Overrides);

    fn read_overrides(
        table: &toml::Table,
        source_path: Option<&Path>,
    ) -> Result<Option<Self::Overrides>, String> {
        table
            .get(Self::key())
            .map(|value| Self::parse_overrides(value, source_path))
            .transpose()
    }

    fn parse_full(value: &toml::Value, source_path: Option<&Path>) -> Result<Self::Value, String> {
        let overrides = Self::parse_overrides(value, source_path)?;
        let mut value = Self::default();
        Self::apply_overrides(&mut value, &overrides);
        Ok(value)
    }
}

pub(crate) fn bool_field(value: &toml::Value, name: &str) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| format!("{name} must be a boolean"))
}

pub(crate) fn string_field<'a>(value: &'a toml::Value, name: &str) -> Result<&'a str, String> {
    value
        .as_str()
        .ok_or_else(|| format!("{name} must be a string"))
}

pub(crate) fn string_array(value: &toml::Value, name: &str) -> Result<Vec<String>, String> {
    value
        .as_array()
        .ok_or_else(|| format!("{name} must be an array"))?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{name} entries must be strings"))
        })
        .collect()
}

pub(crate) fn non_negative_u64(value: &toml::Value, name: &str) -> Result<u64, String> {
    let count = value
        .as_integer()
        .ok_or_else(|| format!("{name} must be an integer"))?;
    u64::try_from(count).map_err(|_| format!("{name} must be non-negative"))
}

pub(crate) fn non_negative_count(value: &toml::Value, name: &str) -> Result<usize, String> {
    let count = value
        .as_integer()
        .ok_or_else(|| format!("{name} must be an integer"))?;
    usize::try_from(count).map_err(|_| format!("{name} must be non-negative"))
}

pub(crate) fn positive_count(value: &toml::Value, name: &str) -> Result<usize, String> {
    let count = non_negative_count(value, name)?;
    if count == 0 {
        return Err(format!("{name} must be at least 1"));
    }
    Ok(count)
}

pub(crate) fn parse_directory_override(
    value: &toml::Value,
    name: &str,
    source_path: Option<&Path>,
) -> Result<PathBuf, String> {
    let directory = string_field(value, name)?;
    if directory.trim().is_empty() {
        return Err(format!("{name} must not be empty"));
    }
    let directory = PathBuf::from(directory);
    if directory.is_relative() {
        let root = source_path
            .and_then(Path::parent)
            .ok_or_else(|| format!("{name} must be absolute when no config path is available"))?;
        Ok(root.join(directory))
    } else {
        Ok(directory)
    }
}
