//! Interaction timing for the interactive shell.

use std::time::Instant;

/// Interaction timing samples emitted through `tracing`.
#[derive(Debug, Default)]
pub(super) struct InteractionTiming {
    input_started: Option<Instant>,
    server_started: Option<Instant>,
}

impl InteractionTiming {
    pub(super) fn begin_input(&mut self) {
        if tracing::enabled!(tracing::Level::TRACE) {
            self.input_started = Some(Instant::now());
        }
    }

    pub(super) fn cancel_input(&mut self) {
        self.input_started = None;
    }

    pub(super) fn finish_input(&mut self) {
        if let Some(started) = self.input_started.take() {
            tracing::trace!(
                latency_us = started.elapsed().as_micros(),
                "input to socket"
            );
        }
    }

    pub(super) fn begin_server(&mut self) {
        if tracing::enabled!(tracing::Level::TRACE) {
            self.server_started = Some(Instant::now());
        }
    }

    pub(super) fn finish_server(&mut self) {
        if let Some(started) = self.server_started.take() {
            tracing::trace!(
                latency_us = started.elapsed().as_micros(),
                "server event to screen"
            );
        }
    }
}
