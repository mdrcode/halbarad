//! Important connection/trait vocabulary for the Halbarad app.
//!
//! This is the seam between the shell and a transport. Implementations may be
//! TCP/telnet, an in-memory test double, or a future transport.

use std::sync::Arc;

use crate::protocol::ProtocolEmitter;

/// Dimensions reported to the peer.
///
/// `rows` is the usable content height after subtracting the local dock, not
/// necessarily the physical terminal height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
}

/// The client's connection to a MUD.
///
/// Owns transport, telnet negotiation, and byte-to-event decoding.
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

    /// Send a GMCP package message. The connection owns Telnet framing and
    /// outgoing compression.
    fn send_gmcp(&mut self, message: &str) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Send a line that must not be echoed back by the adapter.
    ///
    /// A connection may still transmit it; this exists so local/fixture adapters
    /// do not turn secrets into transcript events.
    fn send_secret(&mut self, line: &str) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Yield the next decoded event. `None` means the connection ended.
    fn next_event(&mut self) -> impl Future<Output = Option<Self::Event>> + Send;

    /// Update the peer-visible content dimensions.
    fn resize(
        &mut self,
        size: TerminalSize,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Close and release the connection.
    fn close(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Attach a logical protocol emitter. Transports without journaling ignore it.
    fn set_protocol_emitter(&mut self, _emitter: Option<Arc<dyn ProtocolEmitter>>) {}
}
