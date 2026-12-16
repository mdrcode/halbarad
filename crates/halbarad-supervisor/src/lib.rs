//! Application wiring: lifecycle supervision and interactive shell loop.

mod actions;
mod commands;
mod config;
mod connection;
mod event_loop;
mod help;
mod latency;
mod notice;
mod outcome;
mod scripts;
mod supervisor;

pub use supervisor::{Supervisor, SupervisorBuilder, SupervisorConfig, load_config};

pub(crate) fn boxed_error(error: Box<dyn std::error::Error + Send + Sync>) -> anyhow::Error {
    anyhow::Error::from_boxed(error)
}
