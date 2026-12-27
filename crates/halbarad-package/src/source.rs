use sha2::{Digest, Sha256};
use url::Url;

use crate::error::{Result, err};

pub fn normalize_https_source(input: &str) -> Result<String> {
    let input = input.trim();
    if input.is_empty() {
        return Err(err("source URL must not be empty"));
    }
    if input.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(err(
            "source URL must not contain whitespace or control characters",
        ));
    }
    let mut url = Url::parse(input).map_err(|error| err(format!("invalid source URL: {error}")))?;
    if url.scheme() != "https" {
        return Err(err(
            "only HTTPS Git URLs are supported; SSH, http, file, git, and remote helpers are not accepted",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(err("source URL must not contain credentials"));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(err(
            "source URL must not contain query or fragment selectors",
        ));
    }
    if url.host_str().map(str::is_empty).unwrap_or(true) {
        return Err(err("source URL must include a host"));
    }

    let mut path = url.path().trim_end_matches('/').to_owned();
    if let Some(stripped) = path.strip_suffix(".git") {
        path = stripped.to_owned();
    }
    if path.is_empty() || path == "/" {
        return Err(err("source URL must include a repository path"));
    }
    for segment in path.trim_start_matches('/').split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(err("source URL path contains an invalid segment"));
        }
    }
    url.set_path(&path);
    Ok(url.to_string())
}

pub fn validate_alias(alias: &str) -> Result<()> {
    if alias.is_empty() {
        return Err(err("package alias must not be empty"));
    }
    if alias
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(err(format!("invalid package alias: {alias}")));
    }
    for segment in alias.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.starts_with('.')
            || segment.starts_with('-')
        {
            return Err(err(format!("invalid package alias: {alias}")));
        }
    }
    Ok(())
}

pub fn derive_alias_from_source(source: &str) -> Result<String> {
    let url = Url::parse(source).map_err(|error| err(format!("invalid source URL: {error}")))?;
    let path = url.path().trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let segments = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    let alias = match segments.as_slice() {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [.., owner, repo] => format!("{owner}/{repo}"),
    };
    validate_alias(&alias)
        .map_err(|_| err("could not derive a valid package alias; specify an explicit alias"))?;
    Ok(alias)
}

pub fn derive_alias_from_local(path: &std::path::Path) -> Result<String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            err("could not derive a package alias from the path; specify an explicit alias")
        })?;
    validate_alias(name)
        .map_err(|_| err("could not derive a valid package alias; specify an explicit alias"))?;
    Ok(name.to_owned())
}

pub fn source_id(source: &str) -> String {
    let digest = Sha256::digest(source.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

pub fn is_full_commit(commit: &str) -> bool {
    matches!(commit.len(), 40 | 64)
        && commit
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn validate_commit(commit: &str) -> Result<()> {
    if is_full_commit(commit) {
        Ok(())
    } else {
        Err(err(format!(
            "invalid commit SHA (expected a full lowercase 40- or 64-character hex ID): {commit}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_alias_without_git_suffix() {
        assert_eq!(
            derive_alias_from_source("https://github.com/acme/mume-tools.git").unwrap(),
            "acme/mume-tools"
        );
        assert_eq!(
            derive_alias_from_source("https://github.com/acme/mume-tools.git/").unwrap(),
            "acme/mume-tools"
        );
    }
}
