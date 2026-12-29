//! Tracing for the interactive shell.
//!
//! Logging appends to `halbarad-diagnostics.log` in the configured diagnostics
//! directory. `[diagnostics] enabled`, `directory`, and `log_filter` control
//! logging; diagnostics are disabled by default in tests via user config.
//!
//! Logging is file-only: the terminal UI must never receive diagnostic output
//! on stdout or stderr while raw mode is active.

use anyhow::Context;
use halbarad_config::DiagnosticsConfig;
use halbarad_diagnostics::DiagnosticsPaths;
use halbarad_environment::{create_private_dir_all, open_private_append};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

pub(super) fn init(
    config: &DiagnosticsConfig,
    paths: Option<&DiagnosticsPaths>,
) -> anyhow::Result<Option<WorkerGuard>> {
    let Some(paths) = paths else {
        return Ok(None);
    };
    let path = &paths.log_path;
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
    let filter = match config.log_filter.trim() {
        "" => EnvFilter::new("halbarad=debug"),
        value => EnvFilter::try_new(value).context("parse diagnostics.log_filter")?,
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
