//! Protocol observation seam.
//!
//! The connection adapter owns the protocol boundary and records normalized
//! observations here. Diagnostics journals implement [`ProtocolJournal`]; other
//! observers can implement it without depending on the database layer.

use bytes::Bytes;
use halbarad_telnet::{CharacterEncoding, Negotiation, TelnetCommand, TelnetOption};

/// Which side produced a protocol observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Server,
    Client,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Client => "client",
        }
    }
}

/// A normalized diagnostics observation.
///
/// Observations are logical protocol actions, not encoded wire batches:
/// `Negotiation`, `Subnegotiation`, and `Command` carry the side in `origin` so
/// server-inbound events and client-outbound session frames share one taxonomy.
/// Outbound wire bytes are deferred to a separate raw journal.
///
/// Each variant carries exactly the data valid for that observation kind. This
/// is separate from the functional connection vocabulary; nothing in the
/// application reads these values back.
#[derive(Clone, Debug, PartialEq)]
pub enum ProtocolObservation {
    ApplicationData {
        origin: Origin,
        encoding: CharacterEncoding,
        payload: Bytes,
    },
    /// A WILL/WONT/DO/DONT negotiation frame, inbound or outbound.
    Negotiation {
        origin: Origin,
        command: Negotiation,
        option: TelnetOption,
    },
    /// Raw subnegotiation payload. GMCP module extraction is a diagnostics
    /// concern; the observation preserves the exact payload bytes.
    Subnegotiation {
        origin: Origin,
        option: TelnetOption,
        payload: Bytes,
    },
    Compression {
        origin: Origin,
        enabled: bool,
        option: TelnetOption,
    },
    Echo {
        origin: Origin,
        enabled: bool,
        sga: bool,
    },
    Charset {
        origin: Origin,
        encoding: CharacterEncoding,
    },
    GmcpReady {
        origin: Origin,
        advertised_specs: Vec<String>,
    },
    GmcpDisabled {
        origin: Origin,
    },
    /// A single Telnet command frame, inbound or outbound.
    Command {
        origin: Origin,
        command: TelnetCommand,
    },
    Secret {
        origin: Origin,
        bytes: usize,
        channel: &'static str,
    },
    Error {
        origin: Origin,
        message: String,
    },
}

impl ProtocolObservation {
    pub fn origin(&self) -> Origin {
        match self {
            Self::ApplicationData { origin, .. }
            | Self::Negotiation { origin, .. }
            | Self::Subnegotiation { origin, .. }
            | Self::Compression { origin, .. }
            | Self::Echo { origin, .. }
            | Self::Charset { origin, .. }
            | Self::GmcpReady { origin, .. }
            | Self::GmcpDisabled { origin }
            | Self::Command { origin, .. }
            | Self::Secret { origin, .. }
            | Self::Error { origin, .. } => *origin,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::ApplicationData { .. } => "application_data",
            Self::Negotiation { .. } => "negotiation",
            Self::Subnegotiation { .. } => "subnegotiation",
            Self::Compression { .. } => "compression",
            Self::Echo { .. } => "echo",
            Self::Charset { .. } => "charset",
            Self::GmcpReady { .. } => "gmcp_ready",
            Self::GmcpDisabled { .. } => "gmcp_disabled",
            Self::Command { .. } => "command",
            Self::Secret { .. } => "secret",
            Self::Error { .. } => "error",
        }
    }
}

/// Metadata available once a transport connection succeeds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionStart {
    pub endpoint: String,
    pub client_version: String,
}

/// Outcome of a session end, derived from [`SessionEndDetail`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEndReason {
    Normal,
    Error,
}

impl SessionEndReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Error => "error",
        }
    }
}

/// Why a session ended. Crashes never call this; their rows stay open.
///
/// This is the only session-end value supplied by callers; the outcome
/// ([`SessionEndReason`]) is derived from it so the two stored columns cannot
/// contradict each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEndDetail {
    Closed,
    Quit,
    Disconnect,
    ServerEof,
    ReadError,
    WriteError,
    HandshakeError,
    Shutdown,
    Reaped,
    Error,
}

impl SessionEndDetail {
    pub fn reason(self) -> SessionEndReason {
        match self {
            Self::Closed | Self::Quit | Self::Disconnect | Self::ServerEof => {
                SessionEndReason::Normal
            }
            Self::ReadError
            | Self::WriteError
            | Self::HandshakeError
            | Self::Shutdown
            | Self::Reaped
            | Self::Error => SessionEndReason::Error,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Quit => "quit",
            Self::Disconnect => "disconnect",
            Self::ServerEof => "server_eof",
            Self::ReadError => "read_error",
            Self::WriteError => "write_error",
            Self::HandshakeError => "handshake_error",
            Self::Shutdown => "shutdown",
            Self::Reaped => "reaped",
            Self::Error => "error",
        }
    }
}

/// Synchronous, non-blocking protocol journal.
///
/// Implementations must not block the connection loop. `start_session` returns
/// the generated session id, or `None` when journaling is disabled.
pub trait ProtocolJournal: Send + Sync {
    fn start_session(&self, start: SessionStart) -> Option<String>;
    fn record(&self, session_id: &str, observation: ProtocolObservation);
    fn end_session(&self, session_id: &str, detail: SessionEndDetail);
}
