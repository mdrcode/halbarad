//! Application wiring: lifecycle supervision and interactive shell loop.

use halbarad_engine::TelnetEngine;
use halbarad_script::ScriptedEngine;

mod actions;
mod commands;
mod config;
mod connection;
mod event_loop;
mod help;
mod in_memory;
mod latency;
mod notice;
mod outcome;
mod scripts;
mod supervisor;

pub use connection::AppConnection;
pub use supervisor::{SupervisorConfig, load_config, run_supervisor};

pub type AppEngine = ScriptedEngine<TelnetEngine>;

pub(crate) fn scripted<E>(engine: E) -> anyhow::Result<ScriptedEngine<E>> {
    ScriptedEngine::new(engine)
}

pub(crate) fn boxed_error(error: Box<dyn std::error::Error + Send + Sync>) -> anyhow::Error {
    anyhow::Error::from_boxed(error)
}
