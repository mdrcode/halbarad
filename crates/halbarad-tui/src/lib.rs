//! Terminal UI primitives and crossterm terminal backend for Halbarad.
//!
//! This crate owns the scrollback-preserving renderer and the concrete
//! crossterm terminal session/output backend. The drawing layer stays
//! backend-agnostic through `TerminalSurface` and `TerminalSession`.
//!
//! It must not depend on the application, MUD protocol, AI, or diagnostics.

pub mod dock;
pub mod help;
pub mod renderer;
pub mod size;
pub mod surface;
pub mod terminal_session;

pub use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
pub use dock::{
    ContentRow, DEFAULT_DOCK_ORDER, DockContent, DockLayout, DockOrder, DockOrderError, DockSlot,
    DockView, render_dock,
};
pub use help::HelpPane;
pub use renderer::{DEFAULT_RESIZE_REPLAY_LINES, RenderError, Renderer};
pub use size::Size;
pub use surface::TerminalSurface;
pub use terminal_session::{CrosstermSession, CrosstermSurface, TerminalSession};

/// Begin an atomic synchronized-output frame (`CSI ?2026h`).
pub const BEGIN_SYNCHRONIZED_UPDATE: &[u8] = b"\x1b[?2026h";
/// End an atomic synchronized-output frame (`CSI ?2026l`).
pub const END_SYNCHRONIZED_UPDATE: &[u8] = b"\x1b[?2026l";
