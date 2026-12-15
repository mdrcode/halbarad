//! Application wiring: entrypoint, lifecycle supervision, and interactive shell loop.

mod actions;
mod commands;
mod connection;
mod engine;
mod event_loop;
mod help;
mod latency;
mod notice;
mod outcome;
mod run;
mod scripts;
mod supervisor;

pub(crate) use run::run;
