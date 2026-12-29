//! Application wiring: lifecycle supervision and interactive shell loop.

mod actions;
mod commands;
mod config_commands;
mod connection;
mod error;
mod event_loop;
mod help;
mod history;
mod job;
mod latency;
mod lifecycle;
mod notice;
mod outcome;
mod package_commands;
mod script_commands;
mod session;
mod supervisor;

pub use supervisor::{Supervisor, SupervisorBuilder, SupervisorConfig};

pub(crate) use error::boxed_error;
