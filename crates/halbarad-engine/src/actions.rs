use halbarad_connection::{Prompt, PromptLine};

use crate::events::PromptEchoPolicy;

/// Actions the shell understands from an engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellAction {
    Print(String),
    Prompt(Prompt),
    PromptLine(PromptLine),
    ClearPrompt,
    /// Whether the server is ready for more input.
    Readiness(bool),
    SetPromptEcho(PromptEchoPolicy),
    Secret(bool),
    /// Hide the composer and send input one keystroke at a time.
    CharacterMode(bool),
    StreamChunk(String),
    EndStream,
    /// Send the supplied normal input line.
    SubmitInput(String),
    /// Send the shell's current secret input.
    SubmitSecret,
    Status(String),
    Quit,
}
