//! Protocol emission seam.
//!
//! The connection adapter owns the protocol boundary and emits normalized
//! events here. Diagnostics journals implement [`ProtocolEmitter`]; other observers can
//! implement it without depending on the database layer.

use bytes::Bytes;
use halbarad_telnet::{CharacterEncoding, Negotiation, OutboundFrame, TelnetCommand, TelnetOption};

/// Which side produced a protocol event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Server,
    Client,
    Local,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Client => "client",
            Self::Local => "local",
        }
    }
}

/// Logical protocol event kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolKind {
    ApplicationData,
    TelnetSend,
    Negotiation,
    Subnegotiation,
    Compression,
    Echo,
    Charset,
    GmcpReady,
    GmcpDisabled,
    Command,
    Secret,
    Error,
}

impl ProtocolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApplicationData => "application_data",
            Self::TelnetSend => "telnet_send",
            Self::Negotiation => "negotiation",
            Self::Subnegotiation => "subnegotiation",
            Self::Compression => "compression",
            Self::Echo => "echo",
            Self::Charset => "charset",
            Self::GmcpReady => "gmcp_ready",
            Self::GmcpDisabled => "gmcp_disabled",
            Self::Command => "command",
            Self::Secret => "secret",
            Self::Error => "error",
        }
    }
}

/// Typed metadata for a protocol event. Formatting belongs to the diagnostics
/// writer, not the connection loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolDetail {
    ApplicationData {
        encoding: CharacterEncoding,
    },
    Negotiation {
        command: Negotiation,
        option: TelnetOption,
    },
    Subnegotiation {
        option: TelnetOption,
    },
    Compression {
        enabled: bool,
        option: TelnetOption,
    },
    Echo {
        enabled: bool,
        sga: bool,
    },
    Charset {
        encoding: CharacterEncoding,
    },
    Command {
        command: TelnetCommand,
    },
    Secret {
        bytes: usize,
        channel: &'static str,
    },
    Error {
        message: String,
    },
}

/// A normalized protocol event.
#[derive(Clone, Debug, PartialEq)]
pub struct ProtocolEvent {
    pub origin: Origin,
    pub kind: ProtocolKind,
    pub payload: Option<Bytes>,
    pub frames: Option<Vec<OutboundFrame>>,
    pub detail: Option<ProtocolDetail>,
}

impl ProtocolEvent {
    pub fn new(origin: Origin, kind: ProtocolKind) -> Self {
        Self {
            origin,
            kind,
            payload: None,
            frames: None,
            detail: None,
        }
    }

    pub fn with_payload(mut self, payload: impl Into<Bytes>) -> Self {
        self.payload = Some(payload.into());
        self
    }

    pub fn with_frames(mut self, frames: Vec<OutboundFrame>) -> Self {
        self.frames = Some(frames);
        self
    }

    pub fn with_detail(mut self, detail: ProtocolDetail) -> Self {
        self.detail = Some(detail);
        self
    }
}

/// Metadata available once a transport connection succeeds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionStart {
    pub endpoint: String,
    pub client_version: String,
}

/// Why a session ended. Crashes never call this; their rows stay open.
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

/// Synchronous, non-blocking protocol observer.
///
/// Implementations must not block the connection loop. `start_session` returns
/// the generated session id, or `None` when journaling is disabled.
pub trait ProtocolEmitter: Send + Sync {
    fn start_session(&self, start: SessionStart) -> Option<String>;
    fn emit(&self, session_id: &str, event: ProtocolEvent);
    fn end_session(&self, session_id: &str, reason: SessionEndReason);
}
