use std::ffi::OsString;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::process::Stdio;
use std::time::{Duration, Instant};

use crate::error::{ContextExt, Result, err};
use crate::source::{is_full_commit, validate_commit};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_ERROR_STDERR: usize = 4096;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    pub path: String,
    pub mode: String,
    pub oid: String,
}

pub trait GitBackend: Send + Sync {
    fn check_version<'a>(&'a self) -> BoxFuture<'a, Result<()>>;
    fn ls_remote_default_commit<'a>(&'a self, source: &'a str) -> BoxFuture<'a, Result<String>>;
    fn fetch_commit<'a>(
        &'a self,
        source: &'a str,
        mirror: &'a Path,
        commit: &'a str,
    ) -> BoxFuture<'a, Result<()>>;
    fn list_tree<'a>(
        &'a self,
        mirror: &'a Path,
        commit: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>>;
    fn read_blob<'a>(&'a self, mirror: &'a Path, oid: &'a str) -> BoxFuture<'a, Result<Vec<u8>>>;
}

#[derive(Debug, Clone)]
pub struct SystemGit {
    timeout: Duration,
}

impl Default for SystemGit {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
        }
    }
}

impl SystemGit {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_timeout(timeout: Duration) -> Self {
        Self { timeout }
    }

    async fn run_raw(
        &self,
        args: Vec<OsString>,
        cwd: Option<&Path>,
        operation: &str,
    ) -> Result<std::process::Output> {
        let started = Instant::now();
        tracing::debug!(
            operation = operation,
            args = ?args,
            cwd = ?cwd,
            timeout_ms = self.timeout.as_millis() as u64,
            "starting git command"
        );
        let mut command = tokio::process::Command::new("git");
        command.args(&args);
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("GIT_TERMINAL_PROMPT", "0")
            .kill_on_drop(true);
        let child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let message = if error.kind() == std::io::ErrorKind::NotFound {
                    "system Git executable was not found; install Git 2.30+ and ensure it is on PATH"
                        .to_owned()
                } else {
                    format!("spawn git for {operation}: {error}")
                };
                tracing::warn!(
                    operation = operation,
                    args = ?args,
                    cwd = ?cwd,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    error = %message,
                    "failed to spawn git command"
                );
                return Err(err(message));
            }
        };
        let output = match tokio::time::timeout(self.timeout, child.wait_with_output()).await {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => {
                let message = format!("wait for git {operation}: {error}");
                tracing::warn!(
                    operation = operation,
                    args = ?args,
                    cwd = ?cwd,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    error = %error,
                    "failed to wait for git command"
                );
                return Err(err(message));
            }
            Err(_) => {
                tracing::warn!(
                    operation = operation,
                    args = ?args,
                    cwd = ?cwd,
                    timeout_ms = self.timeout.as_millis() as u64,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "git command timed out"
                );
                return Err(err(format!(
                    "{operation} timed out after {:?}",
                    self.timeout
                )));
            }
        };
        tracing::debug!(
            operation = operation,
            success = output.status.success(),
            status = ?output.status,
            stdout_bytes = output.stdout.len(),
            stderr_bytes = output.stderr.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "git command finished"
        );
        Ok(output)
    }

    async fn run_checked(
        &self,
        args: Vec<OsString>,
        cwd: Option<&Path>,
        operation: &str,
    ) -> Result<std::process::Output> {
        let output = self.run_raw(args, cwd, operation).await?;
        if output.status.success() {
            return Ok(output);
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut detail = stderr.trim().to_owned();
        truncate_detail(&mut detail);
        if detail.is_empty() {
            detail = format!("git exited with {}", output.status);
        }
        tracing::warn!(
            operation = operation,
            status = ?output.status,
            stderr_bytes = output.stderr.len(),
            detail = %detail,
            "git command failed"
        );
        Err(err(format!("{operation} failed: {detail}")))
    }
}

fn truncate_detail(detail: &mut String) {
    if detail.len() <= MAX_ERROR_STDERR {
        return;
    }
    let mut end = MAX_ERROR_STDERR;
    while !detail.is_char_boundary(end) {
        end -= 1;
    }
    detail.truncate(end);
    detail.push_str("...");
}

impl GitBackend for SystemGit {
    fn check_version<'a>(&'a self) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            tracing::debug!("checking system git version");
            let output = self
                .run_raw(vec![OsString::from("--version")], None, "git --version")
                .await?;
            if !output.status.success() {
                tracing::warn!(status = ?output.status, "git --version failed");
                return Err(err("git --version failed"));
            }
            let text = String::from_utf8_lossy(&output.stdout);
            let version = text
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(2))
                .unwrap_or("");
            let mut parts = version.split('.');
            let major = parts.next().and_then(|part| part.parse::<u32>().ok());
            let minor = parts.next().and_then(|part| part.parse::<u32>().ok());
            match (major, minor) {
                (Some(major), Some(minor)) if major > 2 || (major == 2 && minor >= 30) => {
                    tracing::debug!(version = version, "system git version accepted");
                    Ok(())
                }
                (Some(_), Some(_)) => {
                    tracing::warn!(version = version, "system git version is too old");
                    Err(err(format!(
                        "Git 2.30+ is required (found {version}); upgrade Git or adjust PATH"
                    )))
                }
                _ => {
                    tracing::warn!(
                        version = version,
                        raw = %text.trim(),
                        "could not determine system git version"
                    );
                    Err(err(format!(
                        "could not determine Git version from `{text}`; Git 2.30+ is required"
                    )))
                }
            }
        })
    }

    fn ls_remote_default_commit<'a>(&'a self, source: &'a str) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move {
            let started = Instant::now();
            tracing::debug!(source = source, "resolving remote default branch commit");
            let output = self
                .run_checked(
                    vec![
                        OsString::from("ls-remote"),
                        OsString::from("--symref"),
                        OsString::from(source),
                        OsString::from("HEAD"),
                    ],
                    None,
                    "git ls-remote",
                )
                .await?;
            let text = String::from_utf8(output.stdout).map_err(|error| {
                tracing::warn!(
                    source = source,
                    error = %error,
                    "git ls-remote returned non-UTF-8 output"
                );
                err(format!("git ls-remote returned non-UTF-8 output: {error}"))
            })?;
            for line in text.lines() {
                let Some((left, right)) = line.split_once('\t') else {
                    continue;
                };
                if right.trim() != "HEAD" {
                    continue;
                }
                let Some(candidate) = left.split_whitespace().next() else {
                    continue;
                };
                if is_full_commit(candidate) {
                    if let Err(error) = validate_commit(candidate) {
                        tracing::warn!(
                            source = source,
                            commit = candidate,
                            error = %error,
                            "git ls-remote returned an invalid commit"
                        );
                        return Err(error);
                    }
                    let commit = candidate.to_owned();
                    tracing::debug!(
                        source = source,
                        commit = %commit,
                        elapsed_ms = started.elapsed().as_millis() as u64,
                        "resolved remote default branch commit"
                    );
                    return Ok(commit);
                }
            }
            let error = err(format!(
                "remote did not advertise a default-branch HEAD commit for {source}"
            ));
            tracing::warn!(
                source = source,
                elapsed_ms = started.elapsed().as_millis() as u64,
                error = %error,
                "remote default branch commit not found"
            );
            Err(error)
        })
    }

    fn fetch_commit<'a>(
        &'a self,
        source: &'a str,
        mirror: &'a Path,
        commit: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let started = Instant::now();
            tracing::debug!(
                source = source,
                mirror = %mirror.display(),
                commit = commit,
                "fetching package commit"
            );
            if let Err(error) = validate_commit(commit) {
                tracing::warn!(
                    source = source,
                    commit = commit,
                    error = %error,
                    "invalid package commit for fetch"
                );
                return Err(error);
            }
            if let Some(parent) = mirror.parent() {
                halbarad_environment::create_private_dir_all(parent)
                    .context(|| format!("create Git mirror directory {}", parent.display()))
                    .map_err(|error| {
                        tracing::warn!(
                            mirror = %mirror.display(),
                            error = %error,
                            "failed to create Git mirror parent directory"
                        );
                        error
                    })?;
            }
            if !mirror.join("HEAD").exists() {
                tracing::debug!(mirror = %mirror.display(), "initializing bare git mirror");
                halbarad_environment::create_private_dir_all(mirror)
                    .context(|| format!("create Git mirror directory {}", mirror.display()))
                    .map_err(|error| {
                        tracing::warn!(
                            mirror = %mirror.display(),
                            error = %error,
                            "failed to create Git mirror directory"
                        );
                        error
                    })?;
                self.run_checked(
                    vec![
                        OsString::from("init"),
                        OsString::from("--bare"),
                        mirror.as_os_str().to_os_string(),
                    ],
                    None,
                    "git init --bare",
                )
                .await?;
            }
            self.run_checked(
                vec![
                    OsString::from("fetch"),
                    OsString::from("--no-tags"),
                    OsString::from("--no-recurse-submodules"),
                    OsString::from(source),
                    OsString::from(commit),
                ],
                Some(mirror),
                "git fetch",
            )
            .await?;
            tracing::debug!(
                source = source,
                mirror = %mirror.display(),
                commit = commit,
                elapsed_ms = started.elapsed().as_millis() as u64,
                "fetched package commit"
            );
            Ok(())
        })
    }

    fn list_tree<'a>(
        &'a self,
        mirror: &'a Path,
        commit: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        Box::pin(async move {
            let started = Instant::now();
            tracing::debug!(
                mirror = %mirror.display(),
                commit = commit,
                "listing package tree"
            );
            if let Err(error) = validate_commit(commit) {
                tracing::warn!(
                    mirror = %mirror.display(),
                    commit = commit,
                    error = %error,
                    "invalid package commit for tree listing"
                );
                return Err(error);
            }
            let output = self
                .run_checked(
                    vec![
                        OsString::from("ls-tree"),
                        OsString::from("-r"),
                        OsString::from("-z"),
                        OsString::from("--full-tree"),
                        OsString::from(commit),
                    ],
                    Some(mirror),
                    "git ls-tree",
                )
                .await?;
            let parsed = (|| -> Result<Vec<TreeEntry>> {
                let mut entries = Vec::new();
                for record in output.stdout.split(|byte| *byte == 0) {
                    if record.is_empty() {
                        continue;
                    }
                    let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
                        return Err(err("git ls-tree returned a malformed entry"));
                    };
                    let metadata = std::str::from_utf8(&record[..tab]).map_err(|error| {
                        err(format!("git ls-tree metadata is not UTF-8: {error}"))
                    })?;
                    let path = std::str::from_utf8(&record[tab + 1..])
                        .map_err(|error| err(format!("package path is not UTF-8: {error}")))?
                        .to_owned();
                    let mut fields = metadata.split_whitespace();
                    let (Some(mode), Some(kind), Some(oid), None) =
                        (fields.next(), fields.next(), fields.next(), fields.next())
                    else {
                        return Err(err("git ls-tree returned malformed metadata"));
                    };
                    if kind != "blob" {
                        return Err(err(format!(
                            "unsupported non-file package entry `{path}` ({kind})"
                        )));
                    }
                    entries.push(TreeEntry {
                        path,
                        mode: mode.to_owned(),
                        oid: oid.to_owned(),
                    });
                }
                Ok(entries)
            })();
            match parsed {
                Ok(entries) => {
                    tracing::debug!(
                        mirror = %mirror.display(),
                        commit = commit,
                        entries = entries.len(),
                        elapsed_ms = started.elapsed().as_millis() as u64,
                        "listed package tree"
                    );
                    Ok(entries)
                }
                Err(error) => {
                    tracing::warn!(
                        mirror = %mirror.display(),
                        commit = commit,
                        stdout_bytes = output.stdout.len(),
                        elapsed_ms = started.elapsed().as_millis() as u64,
                        error = %error,
                        "failed to parse git ls-tree output"
                    );
                    Err(error)
                }
            }
        })
    }

    fn read_blob<'a>(&'a self, mirror: &'a Path, oid: &'a str) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
            let started = Instant::now();
            tracing::debug!(mirror = %mirror.display(), oid = oid, "reading git blob");
            let output = self
                .run_checked(
                    vec![
                        OsString::from("cat-file"),
                        OsString::from("blob"),
                        OsString::from(oid),
                    ],
                    Some(mirror),
                    "git cat-file",
                )
                .await?;
            tracing::debug!(
                mirror = %mirror.display(),
                oid = oid,
                bytes = output.stdout.len(),
                elapsed_ms = started.elapsed().as_millis() as u64,
                "read git blob"
            );
            Ok(output.stdout)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_error_detail_at_char_boundary() {
        let source = format!("a{}", "é".repeat(MAX_ERROR_STDERR));
        let mut detail = source.clone();
        truncate_detail(&mut detail);
        assert_eq!(detail, format!("{}...", &source[..MAX_ERROR_STDERR - 1]));
    }

    #[test]
    fn keeps_short_error_detail_unchanged() {
        let mut detail = "short error".to_owned();
        truncate_detail(&mut detail);
        assert_eq!(detail, "short error");
    }
}
