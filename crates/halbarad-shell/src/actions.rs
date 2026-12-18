use halbarad_connection::{ServerLine, ServerPrompt, StatusEvent};
use halbarad_input::CompletionHint;

use crate::notice::Notice;

/// Presentation effects consumed by the shell.
///
/// Transport intents and quit decisions belong to the app and never reach the
/// shell action vocabulary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellAction {
    Print(String),
    ServerPrompt(ServerPrompt),
    ServerLine(ServerLine),
    ClearPrompt,
    /// Whether the server is ready for more input.
    Readiness(bool),
    Secret(bool),
    /// Hide the composer and send input one keystroke at a time.
    CharacterMode(bool),
    StreamChunk(String),
    EndStream,
    /// Request a desktop notification.
    Notify {
        title: Option<String>,
        body: String,
    },
    /// Queue a player-facing notice for the next transcript flush.
    Notice(Notice),
    Status(StatusEvent),
    /// Replace the session-scoped completion hints supplied by scripts.
    ReplaceHints(Vec<CompletionHint>),
}
