//! Application wiring: lifecycle supervision and interactive shell loop.

use halbarad_engine::TelnetEngine;
use halbarad_script::ScriptedEngine;

mod actions;
mod commands;
mod connection;
mod event_loop;
mod help;
mod latency;
mod notice;
mod outcome;
mod scripts;
mod supervisor;

pub(crate) use connection::AppConnection;
pub(crate) use supervisor::{SupervisorConfig, run_supervisor};

pub(crate) type AppEngine = ScriptedEngine<TelnetEngine>;

pub(crate) fn scripted<E>(engine: E) -> anyhow::Result<ScriptedEngine<E>> {
    ScriptedEngine::new(engine)
}

pub(super) fn boxed_error(error: Box<dyn std::error::Error + Send + Sync>) -> anyhow::Error {
    anyhow::Error::from_boxed(error)
}
