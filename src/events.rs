use halbarad_telnet::TelnetOption;

/// Decoded event delivered by a `MudConnection` to the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionEvent {
    /// A completed line of application data.
    Line(String),
    /// Server prompt flushed by IAC GA; render live, not as history.
    Prompt(String),
    /// The peer sent IAC GA: it is ready for input.
    Ready,
    /// A Telnet subnegotiation payload not consumed by the session layer.
    Subnegotiation {
        option: TelnetOption,
        payload: Vec<u8>,
    },
}
