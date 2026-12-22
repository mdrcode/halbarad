//! Main-screen terminal rendering primitives for Halbarad.
//!
//! This crate owns the scrollback-preserving renderer. It writes into the
//! terminal's normal screen, keeps finished transcript in native scrollback, and
//! redraws only the live dock/live tail.
//!
//! It must not depend on the application, MUD protocol, AI, or diagnostics.

pub mod dock;
pub mod help;
pub mod lifecycle;
pub mod pinned;
pub mod terminal;
pub mod traits;
pub mod transcript;

pub use dock::{
    ContentRow, DEFAULT_DOCK_ORDER, DockContent, DockLayout, DockOrder, DockOrderError, DockSlot,
    DockView, render_dock,
};
pub use help::HelpPane;
pub use lifecycle::TerminalGuard;
pub use pinned::{DEFAULT_RESIZE_REPLAY_LINES, PinnedError, PinnedRenderer};
pub use terminal::{CrosstermTerminal, Size};
pub use traits::Terminal;
pub use transcript::{
    DEFAULT_TRANSCRIPT_MAX_BYTES, DEFAULT_TRANSCRIPT_MAX_LINES, Transcript, TranscriptSnapshot,
};

/// Begin an atomic synchronized-output frame (`CSI ?2026h`).
pub const BEGIN_SYNCHRONIZED_UPDATE: &[u8] = b"\x1b[?2026h";
/// End an atomic synchronized-output frame (`CSI ?2026l`).
pub const END_SYNCHRONIZED_UPDATE: &[u8] = b"\x1b[?2026l";
