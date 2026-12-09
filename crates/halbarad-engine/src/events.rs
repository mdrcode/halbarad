use halbarad_connection::ConnectionEvent;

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

/// Events fed to the synchronous engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    /// Connection-typed event from `halbarad-connection`.
    ///
    /// Currently Telnet-shaped by design; see the crate-level transport boundary
    /// note. A second transport should introduce neutral event types.
    Connection(ConnectionEvent),
    /// A submitted normal input line.
    Input(String),
    /// A submitted secret was produced; the contents stay in the shell.
    SecretInput,
    /// Monotonic shell time in milliseconds.
    Tick(u64),
}
