//! Protocol capture seam.
//!
//! The connection adapter owns the protocol boundary and emits normalized
//! records here. Persistence implements [`ProtocolSink`]; other observers can
//! implement it without depending on the database layer.

use halbarad_telnet::OutboundFrame;
use serde_json::Value;

/// Which side produced a protocol record.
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

/// A normalized protocol record.
#[derive(Clone, Debug, PartialEq)]
pub struct ProtocolEvent {
    pub origin: Origin,
    pub kind: ProtocolKind,
    pub payload: Option<Vec<u8>>,
    pub frames: Option<Vec<OutboundFrame>>,
    pub detail: Option<Value>,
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

    pub fn with_payload(mut self, payload: impl Into<Vec<u8>>) -> Self {
        self.payload = Some(payload.into());
        self
    }

    pub fn with_frames(mut self, frames: Vec<OutboundFrame>) -> Self {
        self.frames = Some(frames);
        self
    }

    pub fn with_detail(mut self, detail: Value) -> Self {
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
/// the generated session id, or `None` when capture is disabled.
pub trait ProtocolSink: Send + Sync {
    fn start_session(&self, start: SessionStart) -> Option<String>;
    fn record(&self, session_id: &str, event: ProtocolEvent);
    fn end_session(&self, session_id: &str, reason: SessionEndReason);
}
