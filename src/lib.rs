//! Halbarad client library.
//!
//! Config, the in-memory fixture transport, and replay live here. Connection
//! ports and adapters live in `halbarad-connection`; the engine is implemented by
//! `halbarad-engine`; input state lives in `halbarad-input`; terminal plumbing
//! lives in `halbarad-renderer`.

pub mod config;
pub mod in_memory;
pub mod replay;
