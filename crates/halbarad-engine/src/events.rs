use halbarad_connection::ConnectionEvent;

/// Events fed to the synchronous engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    /// Connection-typed event from `halbarad-connection`.
    ///
    /// Currently Telnet-shaped by design; see the crate-level transport boundary
    /// note. A second transport should introduce neutral event types.
    Connection(ConnectionEvent),
    /// A submitted normal input line.
    Input(String),
    /// A submitted secret was produced; the contents stay in the shell.
    SecretInput,
    /// Monotonic shell time in milliseconds.
    Tick(u64),
}
