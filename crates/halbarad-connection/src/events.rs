use halbarad_telnet::{CharacterEncoding, TelnetOption};

/// A live server prompt tagged with its transport generation.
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

/// Decoded event delivered by a `MudConnection` to the shell and session engine.
///
/// This is currently Telnet-shaped. A second transport should introduce a
/// neutral event vocabulary rather than forcing this one to generalize.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionEvent {
    /// A completed line of application data.
    Line(String),
    /// A partial chunk of application data; render as a live stream tail.
    Chunk(String),
    /// Server prompt flushed by IAC GA; render live, not as history.
    ServerPrompt(ServerPrompt),
    /// A completed line from the prompt buffer, tagged so a just-submitted
    /// prompt is not duplicated in history.
    ServerLine(ServerLine),
    /// The peer sent IAC GA: it is ready for input.
    Ready,
    /// Telnet ECHO/SGA state changed.
    Echo { enabled: bool, sga: bool },
    /// GMCP negotiation completed and the handshake was sent.
    GmcpReady,
    /// The peer disabled GMCP.
    GmcpDisabled,
    /// CHARSET negotiation selected a text encoding.
    Charset(CharacterEncoding),
    /// Transport/session status suitable for the HUD.
    Status(String),
    /// A Telnet subnegotiation payload not consumed by the session layer.
    Subnegotiation {
        option: TelnetOption,
        payload: Vec<u8>,
    },
}
