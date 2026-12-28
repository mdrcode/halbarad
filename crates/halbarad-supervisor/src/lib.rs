//! Application wiring: lifecycle supervision and interactive shell loop.

mod actions;
mod commands;
mod config_commands;
mod connection;
mod event_loop;
mod help;
mod history;
mod job;
mod latency;
mod lifecycle;
mod notice;
mod outcome;
mod package_commands;
mod package_output;
mod script_commands;
mod scripts;
mod session;
mod supervisor;

pub use supervisor::{Supervisor, SupervisorBuilder, SupervisorConfig};

pub(crate) fn boxed_error(error: Box<dyn std::error::Error + Send + Sync>) -> anyhow::Error {
    anyhow::Error::from_boxed(error)
}
