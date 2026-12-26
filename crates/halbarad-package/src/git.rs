use std::ffi::OsString;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;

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
        let child = command.spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                err("system Git executable was not found; install Git 2.30+ and ensure it is on PATH")
            } else {
                err(format!("spawn git for {operation}: {error}"))
            }
        })?;
        let output = tokio::time::timeout(self.timeout, child.wait_with_output())
            .await
            .map_err(|_| err(format!("{operation} timed out after {:?}", self.timeout)))?
            .map_err(|error| err(format!("wait for git {operation}: {error}")))?;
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
            let output = self
                .run_raw(vec![OsString::from("--version")], None, "git --version")
                .await?;
            if !output.status.success() {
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
                (Some(major), Some(minor)) if major > 2 || (major == 2 && minor >= 30) => Ok(()),
                (Some(_), Some(_)) => Err(err(format!(
                    "Git 2.30+ is required (found {version}); upgrade Git or adjust PATH"
                ))),
                _ => Err(err(format!(
                    "could not determine Git version from `{text}`; Git 2.30+ is required"
                ))),
            }
        })
    }

    fn ls_remote_default_commit<'a>(&'a self, source: &'a str) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move {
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
                    validate_commit(candidate)?;
                    return Ok(candidate.to_owned());
                }
            }
            Err(err(format!(
                "remote did not advertise a default-branch HEAD commit for {source}"
            )))
        })
    }

    fn fetch_commit<'a>(
        &'a self,
        source: &'a str,
        mirror: &'a Path,
        commit: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            validate_commit(commit)?;
            if let Some(parent) = mirror.parent() {
                halbarad_environment::create_private_dir_all(parent)
                    .context(|| format!("create Git mirror directory {}", parent.display()))?;
            }
            if !mirror.join("HEAD").exists() {
                halbarad_environment::create_private_dir_all(mirror)
                    .context(|| format!("create Git mirror directory {}", mirror.display()))?;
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
            Ok(())
        })
    }

    fn list_tree<'a>(
        &'a self,
        mirror: &'a Path,
        commit: &'a str,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        Box::pin(async move {
            validate_commit(commit)?;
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
            let mut entries = Vec::new();
            for record in output.stdout.split(|byte| *byte == 0) {
                if record.is_empty() {
                    continue;
                }
                let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
                    return Err(err("git ls-tree returned a malformed entry"));
                };
                let metadata = std::str::from_utf8(&record[..tab])
                    .map_err(|error| err(format!("git ls-tree metadata is not UTF-8: {error}")))?;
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
        })
    }

    fn read_blob<'a>(&'a self, mirror: &'a Path, oid: &'a str) -> BoxFuture<'a, Result<Vec<u8>>> {
        Box::pin(async move {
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
