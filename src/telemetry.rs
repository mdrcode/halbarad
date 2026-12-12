//! Tracing for the interactive shell.
//!
//! Logging is on by default and appends to `halbarad.log` in the platform state
//! directory, falling back to the data directory. That means `XDG_STATE_HOME`
//! on Linux, `Application Support` on macOS, and `AppData` on Windows.
//! `HALBARAD_STATE_DIR=<path>` moves the state files; `HALBARAD_STATE_DIR=0`
//! falls back to the data directory. `HALBARAD_LOG=0` disables logging;
//! `HALBARAD_LOG=<path>` overrides just the log. `RUST_LOG` controls filtering
//! and defaults to `halbarad=debug`, which matches every `halbarad_*` crate
//! target by prefix.
//!
//! Logging is file-only: the terminal UI must never receive diagnostic output
//! on stdout or stderr while raw mode is active.

use std::ffi::OsString;
use std::fs::{OpenOptions, create_dir_all};
use std::path::PathBuf;

use anyhow::{Context, Result};
use halbarad_diagnostics::{data_dir, state_dir};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

const LOG_FILE: &str = "halbarad.log";

fn default_log_path() -> PathBuf {
    state_dir()
        .or_else(data_dir)
        .map(|dir| dir.join(LOG_FILE))
        .unwrap_or_else(|| PathBuf::from(LOG_FILE))
}

fn log_path(value: Option<OsString>) -> Option<PathBuf> {
    let Some(value) = value else {
        return Some(default_log_path());
    };
    let text = value.to_string_lossy();
    match text.trim().to_ascii_lowercase().as_str() {
        "" | "1" | "true" | "yes" | "on" => Some(default_log_path()),
        "0" | "false" | "off" | "no" => None,
        _ => Some(PathBuf::from(value)),
    }
}

pub(super) fn init() -> Result<Option<WorkerGuard>> {
    let Some(path) = log_path(std::env::var_os("HALBARAD_LOG")) else {
        return Ok(None);
    };
    let path = match value.to_str() {
        Some("") | Some("1") => PathBuf::from("halbarad.log"),
        _ => PathBuf::from(value),
    };
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("open log file {}", path.display()))?;
    let (writer, guard) = tracing_appender::non_blocking(file);
    // EnvFilter target directives match by prefix, so this covers all current
    // and future `halbarad_*` crates without a growing whitelist.
    let filter = match std::env::var("RUST_LOG") {
        Ok(value) if !value.trim().is_empty() => {
            EnvFilter::try_new(value).context("parse RUST_LOG")?
        }
        Ok(_) | Err(std::env::VarError::NotPresent) => EnvFilter::new("halbarad=debug"),
        Err(error) => return Err(error).context("read RUST_LOG"),
    };
    let layer = fmt::layer()
        .with_ansi(false)
        .with_target(true)
        .with_level(true)
        .with_writer(writer);
    tracing_subscriber::registry()
        .with(filter)
        .with(layer)
        .try_init()
        .context("install tracing subscriber")?;
    Ok(Some(guard))
}

pub(super) fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(panic = %info, location = ?info.location(), "panic");
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_path_is_a_log_file() {
        assert!(default_log_path().ends_with(LOG_FILE));
    }

    #[test]
    fn log_path_honors_disable_and_override() {
        assert!(log_path(None).is_some());
        assert!(log_path(Some(OsString::from("0"))).is_none());
        assert!(log_path(Some(OsString::from("off"))).is_none());
        assert_eq!(
            log_path(Some(OsString::from("/tmp/halbarad.log"))),
            Some(PathBuf::from("/tmp/halbarad.log"))
        );
        assert!(log_path(Some(OsString::from("1"))).is_some());
    }
}
