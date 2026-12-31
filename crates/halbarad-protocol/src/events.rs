use halbarad_telnet::{CharacterEncoding, TelnetOption};
use serde_json::Value;

/// A live server prompt tagged with its prompt-buffer generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerPrompt {
    pub text: String,
    pub generation: u64,
}

/// A completed line from the prompt buffer, tagged with the prompt generation
/// that completed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerLine {
    pub text: String,
    pub generation: u64,
}

/// Decoded protocol event delivered by the connection adapter to the session engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProtocolEvent {
    /// Server prompt boundary (IAC GA or idle partial line); render live, not as history.
    ServerPrompt(ServerPrompt),
    /// A completed line from the prompt buffer, tagged so a just-submitted
    /// prompt is not duplicated in history.
    ServerLine(ServerLine),
    /// The peer sent IAC GA: it is ready for input.
    Ready,
    /// Telnet ECHO/SGA state changed.
    Echo { enabled: bool, sga: bool },
    /// Decoded GMCP module message.
    Gmcp {
        module: String,
        raw: String,
        json: Option<Value>,
    },
    /// GMCP negotiation completed and the handshake was sent.
    GmcpReady { advertised_specs: Vec<String> },
    /// The peer disabled GMCP.
    GmcpDisabled,
    /// CHARSET negotiation selected a text encoding.
    Charset(CharacterEncoding),
    /// MCCP compression started or stopped.
    Compression { enabled: bool, option: TelnetOption },
    /// Protocol-level error reported by the Telnet session.
    ProtocolError(String),
    /// A Telnet subnegotiation payload not consumed by the session layer.
    Subnegotiation {
        option: TelnetOption,
        payload: Vec<u8>,
    },
}

impl ProtocolEvent {
    /// Decode a GMCP subnegotiation payload into a protocol event.
    ///
    /// Returns `None` for invalid UTF-8 or an invalid GMCP envelope; the
    /// caller should preserve the original subnegotiation in that case.
    pub fn gmcp(payload: &[u8]) -> Option<Self> {
        let message = halbarad_telnet::gmcp::parse(payload)?;
        let raw = message.json.to_owned();
        let json = (!raw.is_empty())
            .then(|| halbarad_telnet::gmcp::parse_json(message.module, &raw))
            .flatten();
        Some(Self::Gmcp {
            module: message.module.to_owned(),
            raw,
            json,
        })
    }
}
