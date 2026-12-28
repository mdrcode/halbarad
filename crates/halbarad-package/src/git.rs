use std::ffi::OsString;
use std::fs;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt};

use crate::error::{ContextExt, Result, err};
use crate::source::{is_full_commit, validate_commit};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_ERROR_STDERR: usize = 4096;
const MAX_CAPTURED_OUTPUT: usize = 64 * 1024;
const GIT_REPOSITORY_ENV_VARS: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
];

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait GitBackend: Send + Sync {
    fn check_version<'a>(&'a self) -> BoxFuture<'a, Result<()>>;
    fn ls_remote_default_commit<'a>(&'a self, source: &'a str) -> BoxFuture<'a, Result<String>>;
    fn fetch_commit<'a>(
        &'a self,
        source: &'a str,
        mirror: &'a Path,
        commit: &'a str,
    ) -> BoxFuture<'a, Result<()>>;
    fn checkout_commit<'a>(
        &'a self,
        mirror: &'a Path,
        commit: &'a str,
        destination: &'a Path,
    ) -> BoxFuture<'a, Result<()>>;
}

#[derive(Debug, Clone)]
pub struct SystemGit {
    timeout: Duration,
    env: Vec<(OsString, OsString)>,
}

impl Default for SystemGit {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
            env: Vec::new(),
        }
    }
}

impl SystemGit {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            timeout,
            env: Vec::new(),
        }
    }

    pub fn with_env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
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
        let mut child = match self.build_command(&args, cwd).spawn() {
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
        let Some(mut stdout) = child.stdout.take() else {
            return Err(err(format!("git {operation} did not provide stdout")));
        };
        let Some(mut stderr) = child.stderr.take() else {
            return Err(err(format!("git {operation} did not provide stderr")));
        };
        let captured = async {
            tokio::join!(
                child.wait(),
                read_capped(&mut stdout, MAX_CAPTURED_OUTPUT),
                read_capped(&mut stderr, MAX_CAPTURED_OUTPUT),
            )
        };
        let (status, stdout, stderr) = match tokio::time::timeout(self.timeout, captured).await {
            Ok(captured) => captured,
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
        let status = match status {
            Ok(status) => status,
            Err(error) => {
                tracing::warn!(
                    operation = operation,
                    args = ?args,
                    cwd = ?cwd,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    error = %error,
                    "failed to wait for git command"
                );
                return Err(err(format!("wait for git {operation}: {error}")));
            }
        };
        let (stdout, stdout_overflowed) = match stdout {
            Ok(output) => output,
            Err(error) => {
                tracing::warn!(
                    operation = operation,
                    args = ?args,
                    cwd = ?cwd,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    error = %error,
                    "failed to read git stdout"
                );
                return Err(err(format!("read git {operation} stdout: {error}")));
            }
        };
        let (stderr, stderr_overflowed) = match stderr {
            Ok(output) => output,
            Err(error) => {
                tracing::warn!(
                    operation = operation,
                    args = ?args,
                    cwd = ?cwd,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    error = %error,
                    "failed to read git stderr"
                );
                return Err(err(format!("read git {operation} stderr: {error}")));
            }
        };
        if stdout_overflowed {
            let message =
                format!("{operation} produced more than {MAX_CAPTURED_OUTPUT} bytes of stdout");
            tracing::warn!(
                operation = operation,
                args = ?args,
                cwd = ?cwd,
                stdout_bytes = stdout.len(),
                elapsed_ms = started.elapsed().as_millis() as u64,
                error = %message,
                "git command produced too much stdout"
            );
            return Err(err(message));
        }
        if stderr_overflowed {
            tracing::debug!(
                operation = operation,
                stderr_bytes = stderr.len(),
                "git command stderr exceeded capture limit; draining remainder"
            );
        }
        let output = std::process::Output {
            status,
            stdout,
            stderr,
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

    fn build_command(&self, args: &[OsString], cwd: Option<&Path>) -> tokio::process::Command {
        let mut command = tokio::process::Command::new("git");
        for key in GIT_REPOSITORY_ENV_VARS {
            command.env_remove(key);
        }
        command.args(args);
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("GIT_TERMINAL_PROMPT", "0")
            .envs(self.env.iter().map(|(key, value)| (key, value)))
            .kill_on_drop(true);
        command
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

async fn read_capped<R>(reader: &mut R, limit: usize) -> std::io::Result<(Vec<u8>, bool)>
where
    R: AsyncRead + Unpin + ?Sized,
{
    let mut captured = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut overflowed = false;
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        if captured.len() < limit {
            let remaining = limit - captured.len();
            let keep = remaining.min(read);
            captured.extend_from_slice(&buffer[..keep]);
            if keep < read {
                overflowed = true;
            }
        } else {
            overflowed = true;
        }
    }
    Ok((captured, overflowed))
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
                        OsString::from("--"),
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
            let mirror_exists = match fs::symlink_metadata(mirror) {
                Ok(_) => true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => {
                    return Err(err(format!(
                        "inspect Git mirror {}: {error}",
                        mirror.display()
                    )));
                }
            };
            if !mirror_exists {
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
            } else if !mirror.is_dir() || !mirror.join("HEAD").is_file() {
                let error = err(format!(
                    "Git mirror at {} is incomplete or invalid; delete that directory and retry",
                    mirror.display()
                ));
                tracing::warn!(
                    mirror = %mirror.display(),
                    error = %error,
                    "invalid Git mirror"
                );
                return Err(error);
            }
            self.run_checked(
                vec![
                    OsString::from("fetch"),
                    OsString::from("--quiet"),
                    OsString::from("--no-tags"),
                    OsString::from("--no-recurse-submodules"),
                    OsString::from("--"),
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

    fn checkout_commit<'a>(
        &'a self,
        mirror: &'a Path,
        commit: &'a str,
        destination: &'a Path,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let started = Instant::now();
            tracing::debug!(
                mirror = %mirror.display(),
                commit = commit,
                destination = %destination.display(),
                "checking out package commit"
            );
            if let Err(error) = validate_commit(commit) {
                tracing::warn!(
                    mirror = %mirror.display(),
                    commit = commit,
                    error = %error,
                    "invalid package commit for checkout"
                );
                return Err(error);
            }
            self.run_checked(
                vec![
                    OsString::from("clone"),
                    OsString::from("--quiet"),
                    OsString::from("--local"),
                    OsString::from("--no-checkout"),
                    OsString::from("--no-recurse-submodules"),
                    OsString::from("--template="),
                    OsString::from("--"),
                    mirror.as_os_str().to_os_string(),
                    destination.as_os_str().to_os_string(),
                ],
                None,
                "git clone",
            )
            .await?;
            self.run_checked(
                vec![
                    OsString::from("checkout"),
                    OsString::from("--quiet"),
                    OsString::from("--force"),
                    OsString::from("--detach"),
                    OsString::from(commit),
                ],
                Some(destination),
                "git checkout",
            )
            .await?;
            let git_dir = destination.join(".git");
            fs::remove_dir_all(&git_dir)
                .context(|| format!("remove checkout metadata {}", git_dir.display()))?;
            tracing::debug!(
                mirror = %mirror.display(),
                commit = commit,
                destination = %destination.display(),
                elapsed_ms = started.elapsed().as_millis() as u64,
                "checked out package commit"
            );
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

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

    #[test]
    fn child_git_clears_repository_environment_and_preserves_config() {
        let git = SystemGit::new()
            .with_env("GIT_CONFIG_NOSYSTEM", "1")
            .with_env("GIT_CONFIG_GLOBAL", "/tmp/gitconfig");
        let command = git.build_command(&[OsString::from("--version")], None);
        let envs: std::collections::HashMap<OsString, Option<OsString>> = command
            .as_std()
            .get_envs()
            .map(|(key, value)| (key.to_os_string(), value.map(OsStr::to_os_string)))
            .collect();
        for key in GIT_REPOSITORY_ENV_VARS {
            assert_eq!(
                envs.get(OsStr::new(key)),
                Some(&None),
                "{key} must be removed from inherited child environment"
            );
        }
        assert_eq!(
            envs.get(OsStr::new("GIT_CONFIG_NOSYSTEM")),
            Some(&Some(OsString::from("1")))
        );
        assert_eq!(
            envs.get(OsStr::new("GIT_CONFIG_GLOBAL")),
            Some(&Some(OsString::from("/tmp/gitconfig")))
        );
        assert_eq!(
            envs.get(OsStr::new("GIT_TERMINAL_PROMPT")),
            Some(&Some(OsString::from("0")))
        );
    }

    #[tokio::test]
    async fn caps_and_drains_git_output() {
        use tokio::io::{AsyncWriteExt, duplex};

        let (mut writer, mut reader) = duplex(8);
        let writer_task = tokio::spawn(async move {
            writer.write_all(b"0123456789abcdef").await.unwrap();
        });
        let (captured, overflowed) = read_capped(&mut reader, 10).await.unwrap();
        writer_task.await.unwrap();
        assert_eq!(captured, b"0123456789");
        assert!(overflowed);

        let (mut writer, mut reader) = duplex(8);
        let writer_task = tokio::spawn(async move {
            writer.write_all(b"abc").await.unwrap();
        });
        let (captured, overflowed) = read_capped(&mut reader, 3).await.unwrap();
        writer_task.await.unwrap();
        assert_eq!(captured, b"abc");
        assert!(!overflowed);
    }
}
