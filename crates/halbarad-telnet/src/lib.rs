//! Telnet protocol core for Halbarad.
//!
//! This crate is deliberately transport-free: it parses arbitrary byte chunks
//! into Telnet events, negotiates common options, and exposes MUD subnegotiation
//! payloads. The async TCP adapter lives in the application crate.
//!
//! Implemented:
//! - incremental codec with fragmented IAC/negotiation/subnegotiation handling
//! - IAC escaping and encoding helpers
//! - option negotiation state for common local/remote options
//! - NAWS and terminal-type negotiation/replies
//! - raw subnegotiation delivery plus typed NAWS/TTYPE/GMCP/MSDP/MSSP helpers
//! - MCCP2 server-to-client zlib decompression with stream-end fallback
//! - MCCP3 client-to-server zlib compression
//! - option vocabulary for GMCP, MSDP, MSSP, MCCP2/3, MSP, MXP, ZMP, CHARSET,
//!   LINEMODE, EOR, and unknown options
//!
//! Not implemented yet: MXP/MSP/ZMP rendering, CHARSET conversion, LINEMODE
//! editing, and MUD prompt replacement semantics. Unknown subnegotiations are
//! still delivered raw so adapters can layer them on later.

pub mod codec;
pub mod extensions;
pub mod mccp;
pub mod prompt;
pub mod protocol;
pub mod session;

pub use codec::{TelnetCodec, TelnetEvent};
pub use mccp::{MccpDecoder, MccpEncoder, MccpError};
pub use prompt::{PromptBuffer, PromptLine, PromptSnapshot};
pub use protocol::{Negotiation, TelnetCommand, TelnetOption};
pub use session::{SessionConfig, TelnetSession};
