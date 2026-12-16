//! Shared connection geometry.

/// Dimensions reported to the peer.
///
/// `rows` is the usable content height after subtracting the local dock, not
/// necessarily the physical terminal height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalSize {
    pub cols: u16,
    pub rows: u16,
}
