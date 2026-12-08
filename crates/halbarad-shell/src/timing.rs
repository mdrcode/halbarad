//! Optional interaction timing for the interactive shell.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::Instant;

/// Optional interaction timing samples.
///
/// Set `HALBARAD_TIMING=1` to append to `halbarad-timing.log`, or set it to a
/// path. Samples are emitted as `server_event_to_screen_us=...` and
/// `input_to_socket_us=...`.
pub(super) struct InteractionTiming {
    writer: Option<BufWriter<File>>,
    input_started: Option<Instant>,
    server_started: Option<Instant>,
}

impl InteractionTiming {
    pub(super) fn from_env() -> Self {
        let Some(value) = std::env::var_os("HALBARAD_TIMING") else {
            return Self::disabled();
        };
        let path = match value.to_str() {
            Some("") | Some("1") | None => PathBuf::from("halbarad-timing.log"),
            Some(path) => PathBuf::from(path),
        };
        let writer = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()
            .map(BufWriter::new);
        Self {
            writer,
            input_started: None,
            server_started: None,
        }
    }

    fn disabled() -> Self {
        Self {
            writer: None,
            input_started: None,
            server_started: None,
        }
    }

    fn enabled(&self) -> bool {
        self.writer.is_some()
    }

    pub(super) fn begin_input(&mut self) {
        if self.enabled() {
            self.input_started = Some(Instant::now());
        }
    }

    pub(super) fn cancel_input(&mut self) {
        self.input_started = None;
    }

    pub(super) fn finish_input(&mut self) {
        if let Some(started) = self.input_started.take() {
            self.record("input_to_socket", started);
        }
    }

    pub(super) fn begin_server(&mut self) {
        if self.enabled() {
            self.server_started = Some(Instant::now());
        }
    }

    pub(super) fn finish_server(&mut self) {
        if let Some(started) = self.server_started.take() {
            self.record("server_event_to_screen", started);
        }
    }

    fn record(&mut self, label: &str, started: Instant) {
        if let Some(writer) = self.writer.as_mut() {
            let _ = writeln!(writer, "{label}_us={}", started.elapsed().as_micros());
        }
    }
}
