//! Telnet protocol core and connection adapter for Halbarad.
//!
//! This submodule parses arbitrary byte chunks into Telnet events, negotiates
//! common options, and exposes MUD subnegotiation payloads. The async Telnet
//! `MudConnection` adapter lives in [`adapter`].
//!
//! Implemented:
//! - incremental codec with fragmented IAC/negotiation/subnegotiation handling
//! - IAC escaping and encoding helpers
//! - option negotiation state for common local/remote options
//! - NAWS and terminal-type negotiation/replies
//! - raw subnegotiation delivery plus typed NAWS/TTYPE/GMCP/MSDP/MSSP helpers
//! - MCCP2 server-to-client zlib decompression with stream-end fallback
//! - MCCP3 client-to-server zlib compression
//! - RFC 2066 CHARSET negotiation and UTF-8/Latin-1/ASCII decoding helpers
//! - option vocabulary for GMCP, MSDP, MSSP, MCCP2/3, MSP, MXP, ZMP, CHARSET,
//!   LINEMODE, EOR, and unknown options
//!
//! Not implemented yet: MXP/MSP/ZMP rendering and LINEMODE editing. Unknown
//! subnegotiations are still delivered raw so adapters can layer them on later.

pub mod adapter;
pub mod charset;
pub mod codec;
pub mod encoding;
pub mod extensions;
pub mod gmcp;
pub mod mccp;
pub mod prompt;
pub mod protocol;
pub mod session;

pub use adapter::TelnetConnection;
pub use charset::CharsetMessage;
pub use codec::{TelnetCodec, TelnetEvent};
pub use encoding::CharacterEncoding;
pub use mccp::{MccpDecoder, MccpEncoder, MccpError};
pub use prompt::{PromptBuffer, PromptLine, PromptSnapshot};
pub use protocol::{Negotiation, TelnetCommand, TelnetOption};
pub use session::{SessionConfig, TelnetSession};
