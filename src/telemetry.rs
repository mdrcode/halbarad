//! Tracing for the interactive shell.
//!
//! Logging appends to `halbarad-diagnostics.log` in the configured diagnostics
//! directory. `[diagnostics] enabled` and `directory` control logging;
//! `RUST_LOG` controls tracing filtering (default `halbarad=debug`).
//!
//! Logging is file-only: the terminal UI must never receive diagnostic output
//! on stdout or stderr while raw mode is active.

use std::path::Path;

use anyhow::Context;
use halbarad_config::{create_private_dir_all, open_private_append};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

pub(super) fn init(log_path: Option<&Path>) -> anyhow::Result<Option<WorkerGuard>> {
    let Some(path) = log_path else {
        return Ok(None);
    };
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        create_private_dir_all(parent)
            .with_context(|| format!("create log directory {}", parent.display()))?;
    }
    let file =
        open_private_append(path).with_context(|| format!("open log file {}", path.display()))?;
    let (writer, guard) = tracing_appender::non_blocking(file);
    // EnvFilter target directives match by prefix, so this covers all current
    // and future `halbarad_*` crates without a growing whitelist.
    let filter = match std::env::var_os("RUST_LOG") {
        Some(value) => {
            let value = value.to_string_lossy();
            if value.trim().is_empty() {
                EnvFilter::new("halbarad=debug")
            } else {
                EnvFilter::try_new(value).context("parse RUST_LOG")?
            }
        }
        None => EnvFilter::new("halbarad=debug"),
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
