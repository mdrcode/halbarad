//! Main-screen terminal rendering primitives for Halbarad.
//!
//! This crate owns the scrollback-preserving renderer. It writes into the
//! terminal's normal screen, keeps finished transcript in native scrollback, and
//! redraws only the live dock/live tail.
//!
//! It must not depend on the application, MUD protocol, AI, or persistence.

pub mod dock;
pub mod help;
pub mod input;
pub mod lifecycle;
pub mod pinned;
pub mod renderer;
pub mod stream;
pub mod terminal;
pub mod traits;

pub use dock::{DockChrome, DockContent, DockView, RuleChrome, render_dock};
pub use help::HelpPane;
pub use input::character_input;
pub use lifecycle::TerminalGuard;
pub use pinned::{PinnedError, PinnedRenderer};
pub use renderer::Renderer;
pub use stream::StreamBuffer;
pub use terminal::{CrosstermTerminal, Size};
pub use traits::Terminal;

/// Begin an atomic synchronized-output frame (`CSI ?2026h`).
pub const BEGIN_SYNCHRONIZED_UPDATE: &[u8] = b"\x1b[?2026h";
/// End an atomic synchronized-output frame (`CSI ?2026l`).
pub const END_SYNCHRONIZED_UPDATE: &[u8] = b"\x1b[?2026l";
