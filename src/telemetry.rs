//! Tracing for the interactive shell.
//!
//! Logging is on by default and appends to `halbarad-diagnostics.log` in the
//! diagnostics directory: `$XDG_CACHE_HOME/halbarad` or `~/.cache/halbarad` on Unix, and
//! `%LOCALAPPDATA%\halbarad\diagnostics` on Windows.
//! `HALBARAD_DIAGNOSTICS_DIR=<path>` moves the diagnostics files. A value of
//! `0`, `false`, `off`, or `no` disables diagnostics storage, including logging.
//! `HALBARAD_DIAGNOSTICS=0` disables the diagnostics journaling database but
//! does not disable this tracing log. `RUST_LOG` controls filtering and
//! defaults to `halbarad=debug`, which matches every `halbarad_*` crate target
//! by prefix.
//!
//! Logging is file-only: the terminal UI must never receive diagnostic output
//! on stdout or stderr while raw mode is active.

use std::fs::{OpenOptions, create_dir_all};

use anyhow::{Context, Result};
use halbarad_environment::HalbaradEnvironment;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

pub(super) fn init() -> Result<Option<WorkerGuard>> {
    let environment = HalbaradEnvironment::from_env();
    let Some(path) = environment.directories.diagnostics_log_path() else {
        return Ok(None);
    };
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        create_dir_all(parent)
            .with_context(|| format!("create log directory {}", parent.display()))?;
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("open log file {}", path.display()))?;
    let (writer, guard) = tracing_appender::non_blocking(file);
    // EnvFilter target directives match by prefix, so this covers all current
    // and future `halbarad_*` crates without a growing whitelist.
    let filter = match environment.rust_log {
        Some(value) if !value.to_string_lossy().trim().is_empty() => {
            EnvFilter::try_new(value.to_string_lossy()).context("parse RUST_LOG")?
        }
        _ => EnvFilter::new("halbarad=debug"),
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
