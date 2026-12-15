//! Application wiring: entrypoint, lifecycle supervision, and interactive shell loop.

mod actions;
mod commands;
mod connection;
mod context;
mod engine;
mod event_loop;
mod help;
mod latency;
mod notice;
mod outcome;
mod run;
mod scripts;
mod supervisor;
mod user_state;

pub(crate) use run::run;
