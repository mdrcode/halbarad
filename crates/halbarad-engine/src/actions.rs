use halbarad_protocol::{ServerLine, ServerPrompt};
use halbarad_transcript::Annotation;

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
    ServerLine {
        line: ServerLine,
        annotations: Vec<Annotation>,
    },
    ClearPrompt,
    /// Whether the server is ready for more input.
    Readiness(bool),
    Secret(bool),
    /// Hide the composer and send input one keystroke at a time.
    CharacterMode(bool),
    /// Set the active character in the durable user context.
    SetCharacter(String),
    /// Clear the active character while keeping the endpoint context.
    ClearCharacter,
    /// Replace one ambient context annotation for future committed lines.
    SetContextAnnotation(Annotation),
    /// Remove one ambient context annotation by kind.
    ClearContextAnnotation(String),
    /// Remove all ambient context annotations.
    ClearContextAnnotations,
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
    /// Replace the session-scoped completion hints supplied by scripts.
    ReplaceHints(Vec<CompletionHint>),
}
