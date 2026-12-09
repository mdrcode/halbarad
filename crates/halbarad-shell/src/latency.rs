//! Trace-only interaction latency instrumentation.

use std::time::Instant;

use halbarad_connection::ConnectionEvent;

const TARGET: &str = "halbarad::latency";

/// End-to-end latency samples emitted through `tracing`.
#[derive(Debug, Default)]
pub(super) struct LatencyProbe {
    input_started: Option<Instant>,
    server_started: Option<Instant>,
    server_kind: Option<&'static str>,
    render_started: Option<Instant>,
}

impl LatencyProbe {
    pub(super) fn begin_input(&mut self) {
        if enabled() {
            self.input_started = Some(Instant::now());
        }
    }

    pub(super) fn cancel_input(&mut self) {
        self.input_started = None;
    }

    pub(super) fn finish_input(&mut self, lines: usize, secret: bool) {
        if let Some(started) = self.input_started.take() {
            tracing::trace!(
                target: TARGET,
                metric = "input_latency",
                duration_us = micros(started),
                lines = lines,
                secret = secret,
                "latency"
            );
        }
    }

    pub(super) fn begin_server_event(&mut self, event: &ConnectionEvent) {
        let kind = match event {
            ConnectionEvent::Line(_) => "line",
            ConnectionEvent::ServerPrompt(_) => "server_prompt",
            ConnectionEvent::ServerLine(_) => "server_line",
            _ => return,
        };
        if enabled() {
            self.server_started = Some(Instant::now());
            self.server_kind = Some(kind);
        }
    }

    pub(super) fn cancel_server_event(&mut self) {
        self.server_started = None;
        self.server_kind = None;
    }

    pub(super) fn begin_render(&mut self) {
        if enabled() {
            self.render_started = Some(Instant::now());
        }
    }

    pub(super) fn finish_render(&mut self, rows: usize) {
        if let Some(started) = self.render_started.take() {
            tracing::trace!(
                target: TARGET,
                metric = "render_latency",
                duration_us = micros(started),
                rows = rows,
                "latency"
            );
        }
        if let Some(started) = self.server_started.take() {
            tracing::trace!(
                target: TARGET,
                metric = "server_latency",
                duration_us = micros(started),
                event_kind = self.server_kind.take().unwrap_or("unknown"),
                "latency"
            );
        }
    }
}

fn enabled() -> bool {
    tracing::enabled!(target: TARGET, tracing::Level::TRACE)
}

fn micros(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}
