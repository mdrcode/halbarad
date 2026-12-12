//! Tracing for the interactive shell.
//!
//! Logging is on by default and appends to `halbarad.log` in the platform state
//! directory, falling back to the data directory. That means `XDG_STATE_HOME`
//! on Linux, `Application Support` on macOS, and `AppData` on Windows.
//! `HALBARAD_STATE_DIR=<path>` moves the state files; `HALBARAD_STATE_DIR=0`
//! disables state storage, including logging. `RUST_LOG` controls filtering and
//! defaults to `halbarad=debug`, which matches every `halbarad_*` crate target
//! by prefix.
//!
//! Logging is file-only: the terminal UI must never receive diagnostic output
//! on stdout or stderr while raw mode is active.

use std::fs::{OpenOptions, create_dir_all};

use anyhow::{Context, Result};
use halbarad_diagnostics::state_dir;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

const LOG_FILE: &str = "halbarad.log";

pub(super) fn init() -> Result<Option<WorkerGuard>> {
    let Some(path) = state_dir().map(|dir| dir.join(LOG_FILE)) else {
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
