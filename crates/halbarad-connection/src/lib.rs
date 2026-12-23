//! Async Telnet connection adapter for Halbarad.
//!
//! The crate owns `TelnetConnection` (socket, line assembly, async transport).
//! The synchronous Telnet protocol core lives in `halbarad-telnet`; shared
//! connection/session and protocol-journal vocabulary lives in
//! `halbarad-protocol`.

pub mod adapter;

pub use adapter::TelnetConnection;
