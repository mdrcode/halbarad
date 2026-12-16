//! Application wiring: lifecycle supervision and interactive shell loop.

use std::error::Error;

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

pub(crate) fn scripted<E>(engine: E) -> Result<ScriptedEngine<E>, Box<dyn Error>> {
    ScriptedEngine::new(engine)
        .map_err(|error| Box::new(std::io::Error::other(error.to_string())) as Box<dyn Error>)
}
