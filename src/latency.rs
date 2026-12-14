//! Trace-only interaction latency instrumentation.

use std::time::Instant;

use halbarad_connection::ConnectionEvent;

const TARGET: &str = "halbarad::latency";

/// End-to-end latency samples emitted through `tracing`.
#[derive(Debug, Default)]
pub(crate) struct LatencyProbe {
    submit_started: Option<Instant>,
    server_started: Option<Instant>,
    event_kind: Option<&'static str>,
    frame_started: Option<Instant>,
}

impl LatencyProbe {
    pub(crate) fn begin_submit(&mut self) {
        if enabled() {
            self.submit_started = Some(Instant::now());
        }
    }

    pub(crate) fn cancel_submit(&mut self) {
        self.submit_started = None;
    }

    pub(crate) fn finish_submit(&mut self, lines: usize, secret: bool) {
        if let Some(started) = self.submit_started.take() {
            tracing::trace!(
                target: TARGET,
                metric = "shell_submit_to_send",
                duration_us = micros(started),
                lines = lines,
                secret = secret,
                "latency"
            );
        }
    }

    pub(crate) fn begin_server_event(&mut self, event: &ConnectionEvent) {
        let kind = match event {
            ConnectionEvent::Line(_) => "raw_line",
            ConnectionEvent::Chunk(_) => "chunk",
            ConnectionEvent::ServerPrompt(_) => "prompt",
            ConnectionEvent::ServerLine(_) => "line",
            _ => return,
        };
        if enabled() {
            self.server_started = Some(Instant::now());
            self.event_kind = Some(kind);
        }
    }

    pub(crate) fn cancel_server_event(&mut self) {
        self.server_started = None;
        self.event_kind = None;
    }

    pub(crate) fn begin_frame(&mut self) {
        if enabled() {
            self.frame_started = Some(Instant::now());
        }
    }

    pub(crate) fn finish_frame(&mut self, rows: usize) {
        if let Some(started) = self.frame_started.take() {
            tracing::trace!(
                target: TARGET,
                metric = "shell_frame_render",
                duration_us = micros(started),
                rows = rows,
                "latency"
            );
        }
        if let Some(started) = self.server_started.take() {
            tracing::trace!(
                target: TARGET,
                metric = "shell_server_event_to_render",
                duration_us = micros(started),
                event_kind = self.event_kind.take().unwrap_or("unknown"),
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
