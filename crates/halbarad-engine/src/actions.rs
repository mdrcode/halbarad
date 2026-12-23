use halbarad_command::Command;
use halbarad_connection::{ServerLine, ServerPrompt, StatusEvent};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionHint {
    pub text: String,
    /// Command aliases for which this hint applies; empty means any command.
    pub commands: Vec<String>,
}

/// Actions the engine produces.
///
/// The app translates these into shell presentation effects, outbound
/// transport operations, or lifecycle outcomes. The shell does not depend on
/// this vocabulary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineAction {
    /// Raw script output text; newlines must be present in the text.
    ScriptOutput(String),
    /// Complete engine-local output text.
    EngineOutput(String),
    ServerPrompt(ServerPrompt),
    ServerLine(ServerLine),
    ClearPrompt,
    /// Whether the server is ready for more input.
    Readiness(bool),
    Secret(bool),
    /// Hide the composer and send input one keystroke at a time.
    CharacterMode(bool),
    /// GMCP `Char.Name` update: `Some(name)` identifies the character,
    /// `None` explicitly clears the active character.
    GmcpCharName(Option<String>),
    /// Send the supplied normal input line.
    SubmitInput(String),
    /// Send the current secret input.
    SubmitSecret,
    /// Send a GMCP module message.
    SendGmcp(String),
    /// Request a desktop notification.
    Notify {
        title: Option<String>,
        body: String,
    },
    /// Informational player-facing notice.
    Notice(String),
    /// Nonfatal warning notice.
    Warning(String),
    /// Nonfatal error notice.
    Error(String),
    /// Invalid command usage; the app formats the warning.
    Usage(Command),
    Status(StatusEvent),
    /// Replace the session-scoped completion hints supplied by scripts.
    ReplaceHints(Vec<CompletionHint>),
}
