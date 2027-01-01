use halbarad_input::CompletionHint;
use halbarad_protocol::{ServerLine, ServerPrompt};
use halbarad_transcript::Annotation;

use crate::notice::Notice;

/// Presentation effects consumed by the shell.
///
/// Transport intents and quit decisions belong to the app and never reach the
/// shell action vocabulary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellAction {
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
    /// Raw script output text; newlines complete transcript lines.
    ScriptOutput(String),
    /// Complete engine-local output text; commits lines immediately.
    EngineOutput(String),
    /// Request a desktop notification.
    Notify {
        title: Option<String>,
        body: String,
    },
    /// Commit a player-facing notice immediately in action order.
    Notice(Notice),
    /// Replace the session-scoped completion hints supplied by scripts.
    ReplaceHints(Vec<CompletionHint>),
    /// Replace one ambient context annotation for future committed lines.
    SetContextAnnotation(Annotation),
    /// Remove one ambient context annotation by kind.
    ClearContextAnnotation(String),
    /// Remove all ambient context annotations.
    ClearContextAnnotations,
}
