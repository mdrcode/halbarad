//! Trace-only interaction latency instrumentation.

use std::time::{Duration, Instant};

use halbarad_protocol::ProtocolEvent;
use halbarad_shell::FrameTimings;

const TARGET: &str = "halbarad::latency";

/// End-to-end latency samples emitted through `tracing`.
#[derive(Debug, Default)]
pub(super) struct LatencyProbe {
    submit_started: Option<Instant>,
    server_started: Option<Instant>,
    event_kind: Option<&'static str>,
    frame_started: Option<Instant>,
}

impl LatencyProbe {
    pub(super) fn begin_submit(&mut self) {
        if enabled() {
            self.submit_started = Some(Instant::now());
        }
    }

    pub(super) fn cancel_submit(&mut self) {
        self.submit_started = None;
    }

    pub(super) fn finish_submit(&mut self, lines: usize, secret: bool) {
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

    pub(super) fn begin_server_event(&mut self, event: &ProtocolEvent) {
        let kind = match event {
            ProtocolEvent::ServerPrompt(_) => "prompt",
            ProtocolEvent::ServerLine(_) => "line",
            _ => return,
        };
        if enabled() {
            self.server_started = Some(Instant::now());
            self.event_kind = Some(kind);
        }
    }

    pub(super) fn cancel_server_event(&mut self) {
        self.server_started = None;
        self.event_kind = None;
    }

    pub(super) fn begin_frame(&mut self) {
        if enabled() {
            self.frame_started = Some(Instant::now());
        }
    }

    pub(super) fn finish_frame(&mut self, rows: usize, timings: FrameTimings) {
        if let Some(started) = self.frame_started.take() {
            tracing::trace!(
                target: TARGET,
                metric = "shell_frame_render",
                duration_us = micros(started),
                rows = rows,
                "latency"
            );
            tracing::trace!(
                target: TARGET,
                metric = "shell_frame_build",
                duration_us = duration_micros(timings.build),
                "latency"
            );
            tracing::trace!(
                target: TARGET,
                metric = "shell_frame_write",
                duration_us = duration_micros(timings.write),
                "latency"
            );
            tracing::trace!(
                target: TARGET,
                metric = "shell_frame_flush",
                duration_us = duration_micros(timings.flush),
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
    duration_micros(started.elapsed())
}

fn duration_micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}
