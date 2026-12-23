//! Structured session status shared by the engine and shell.
//!
//! The engine/session policy produces these values; the shell owns user-facing
//! wording. Keeping the vocabulary here avoids a shell-to-engine dependency
//! while leaving presentation in the shell.

/// Typed session status. The shell owns the user-facing wording.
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
    Telnet { option: String, bytes: usize },
    Charset(String),
    Compression { enabled: bool, option: String },
    PasswordInput,
    ProtocolError(String),
}
