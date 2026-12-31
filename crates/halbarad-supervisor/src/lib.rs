//! Application wiring: lifecycle supervision and interactive shell loop.

mod actions;
mod commands;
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
mod render_commands;
mod script_commands;
mod session;
mod startup;
mod supervisor;

pub use supervisor::{StartupTarget, Supervisor, SupervisorBuilder, SupervisorOptions};

pub(crate) use error::boxed_error;
