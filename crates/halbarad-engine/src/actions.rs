use halbarad_connection::{ServerLine, ServerPrompt, StatusEvent};

/// Actions the engine produces.
///
/// The app translates these into shell presentation effects, outbound
/// transport operations, or lifecycle outcomes. The shell does not depend on
/// this vocabulary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineAction {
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
    /// Send the supplied normal input line.
    SubmitInput(String),
    /// Send the current secret input.
    SubmitSecret,
    /// Send a GMCP package message.
    SendGmcp(String),
    /// Request a desktop notification.
    Notify {
        title: Option<String>,
        body: String,
    },
    Status(StatusEvent),
    Quit,
}
