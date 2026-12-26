use std::path::PathBuf;

use crate::error::{Result, err};

pub fn validate_relative_path(path: &str) -> Result<PathBuf> {
    if path.is_empty() {
        return Err(err("package path must not be empty"));
    }
    if path.starts_with('/') || path.contains('\\') {
        return Err(err(format!("unsafe package path: {path}")));
    }
    if path.chars().any(char::is_control) {
        return Err(err(format!("unsafe package path: {path}")));
    }
    let mut out = PathBuf::new();
    for component in path.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(err(format!("unsafe package path: {path}")));
        }
        if component.ends_with('.') || component.ends_with(' ') {
            return Err(err(format!("unsafe package path: {path}")));
        }
        if component.contains(['<', '>', ':', '"', '|', '?', '*']) {
            return Err(err(format!("unsafe package path: {path}")));
        }
        if is_reserved_windows_name(component) {
            return Err(err(format!("unsafe package path: {path}")));
        }
        out.push(component);
    }
    Ok(out)
}

fn is_reserved_windows_name(component: &str) -> bool {
    let stem = component
        .split_once('.')
        .map_or(component, |(stem, _)| stem)
        .trim_end_matches([' ', '.'])
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && (b'1'..=b'9').contains(&stem.as_bytes()[3]))
}
