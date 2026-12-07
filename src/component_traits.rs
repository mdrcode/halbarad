//! Canonical component contracts for Halbarad.
//!
//! This file is the architectural spine. Read it first. Every important
//! cross-component boundary belongs here; implementations do not.
//!
//! Rules:
//! - Contracts use domain types or associated types, never framework types
//!   (ratatui, crossterm, tokio, reqwest, SeaORM, telnet internals).
//! - Add a trait only when it earns a boundary: a test double, a second
//!   implementation, a process/thread boundary, or an irreversible dependency
//!   inversion. Otherwise use a concrete type.
//! - Keep this file small enough to read in one sitting. Adapters, policy, and
//!   implementation details belong elsewhere.
//! - These are ports, not a framework. `impl Future` methods are not
//!   dyn-compatible; prefer generics until dynamic dispatch is required.

/// Terminal dimensions used by the connection for resize negotiation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
}

/// The client's connection to a MUD.
///
/// Owns transport, telnet negotiation, and byte-to-event decoding. Implementations
/// may be TCP/telnet, an in-memory test double, or a future transport.
pub trait MudConnection {
    type Event;
    type Error;

    /// Establish and negotiate the connection.
    fn connect(&mut self, endpoint: &str) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Send one logical input line; the connection owns line endings.
    fn send_line(&mut self, line: &str) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Send raw terminal input bytes without adding line endings.
    ///
    /// Used by character-at-a-time mode. The connection still owns Telnet
    /// escaping and any outgoing compression.
    fn send_bytes(&mut self, bytes: &[u8]) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Send a line that must not be echoed back by the adapter.
    ///
    /// A connection may still transmit it; this exists so local/demo adapters
    /// do not turn secrets into transcript events.
    fn send_secret(&mut self, line: &str) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Yield the next decoded event. `None` means the connection ended.
    fn next_event(&mut self) -> impl Future<Output = Option<Self::Event>> + Send;

    /// Update terminal dimensions.
    fn resize(
        &mut self,
        size: TerminalSize,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Close and release the connection.
    fn close(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

/// The pure semantic state machine for the client.
///
/// No I/O, no async, no terminal access. Feed it connection/UI events and receive
/// actions for the shell to apply. It should be trivially testable.
pub trait MudEngine {
    type Event;
    type Action;

    /// Apply one event and return the actions it produced.
    fn apply(&mut self, event: Self::Event) -> Vec<Self::Action>;
}

/// The user-facing shell.
///
/// Owns the terminal, input, rendering, and the composition/run loop. It drives
/// the engine and connection; it does not implement protocol or game semantics.
pub trait UserInterface {
    type Connection: MudConnection;
    type Engine: MudEngine;
    type Error;

    /// Run the interface until shutdown.
    fn run(
        &mut self,
        engine: Self::Engine,
        connection: Self::Connection,
    ) -> Result<(), Self::Error>;
}
