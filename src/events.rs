use halbarad_telnet::TelnetOption;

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
    Prompt(String),
    /// The peer sent IAC GA: it is ready for input.
    Ready,
    /// Telnet ECHO/SGA state changed.
    Echo { enabled: bool, sga: bool },
    /// Transport/session status suitable for the HUD.
    Status(String),
    /// A Telnet subnegotiation payload not consumed by the session layer.
    Subnegotiation {
        option: TelnetOption,
        payload: Vec<u8>,
    },
}
