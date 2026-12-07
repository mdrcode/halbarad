use halbarad_telnet::{CharacterEncoding, TelnetOption};

/// A live server prompt tagged with its transport generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    pub generation: u64,
}

/// A completed line from the prompt buffer, tagged with the prompt generation
/// that completed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptLine {
    pub text: String,
    pub generation: u64,
}

/// How submitted prompts are echoed into history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PromptEchoPolicy {
    /// Join the prompt and submitted input on one line.
    #[default]
    Inline,
    /// Echo the prompt, then the local `> input` line.
    Separate,
    /// Omit the prompt echo and only show local input.
    Off,
}

impl PromptEchoPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inline => "inline",
            Self::Separate => "separate",
            Self::Off => "off",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "inline" => Some(Self::Inline),
            "separate" => Some(Self::Separate),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

impl std::fmt::Display for PromptEchoPolicy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Events fed to the pure engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    /// Decoded event from the connection.
    Connection(ConnectionEvent),
    /// A submitted normal input line.
    Input(String),
    /// A submitted secret was produced; the contents stay in the shell.
    SecretInput,
}

/// Decoded event delivered by a `MudConnection` to the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionEvent {
    /// A completed line of application data.
    Line(String),
    /// Server prompt flushed by IAC GA; render live, not as history.
    Prompt(Prompt),
    /// A completed line from the prompt buffer, tagged so a just-submitted
    /// prompt is not duplicated in history.
    PromptLine(PromptLine),
    /// The peer sent IAC GA: it is ready for input.
    Ready,
    /// Telnet ECHO/SGA state changed.
    Echo { enabled: bool, sga: bool },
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
