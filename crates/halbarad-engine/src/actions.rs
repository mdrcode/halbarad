use halbarad_connection::telnet::{CharacterEncoding, TelnetOption};
use halbarad_connection::{Prompt, PromptLine};

use crate::events::PromptEchoPolicy;
use crate::gmcp::{CharName, CharVitals, CommText, Conditions, RoomChars};

/// Typed engine status. The shell owns the user-facing wording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusEvent {
    ServerClosing,
    EchoMasked,
    EchoCharacter,
    EchoClient,
    Gmcp(String),
    Msdp { variables: usize },
    MsdpMalformed,
    Mssp { variables: usize },
    MsspMalformed,
    Telnet { option: TelnetOption, bytes: usize },
    Charset(CharacterEncoding),
    PromptEcho(PromptEchoPolicy),
    PromptEchoUsage,
    PasswordInput,
    Transport(String),
    Text(String),
}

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
    /// Send a GMCP package message.
    SendGmcp(String),
    /// Updated character identity from GMCP.
    CharName(CharName),
    /// Active condition flags from the Group module.
    Conditions(Conditions),
    /// Current room occupants.
    RoomChars(RoomChars),
    /// One channel message from GMCP.
    CommText(CommText),
    /// Updated character vitals from GMCP.
    Vitals(CharVitals),
    Status(StatusEvent),
    Quit,
}
