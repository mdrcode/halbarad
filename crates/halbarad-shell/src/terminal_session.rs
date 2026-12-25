//! Shell-owned terminal session: raw mode, input stream, and crossterm output backend.

use std::io::{self, Stdout, Write};

use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange, Event,
    EventStream,
};
use crossterm::terminal;
use futures_util::StreamExt;
use halbarad_renderer::{RenderSurface, Size};

/// Terminal raw-mode, bracketed-paste, and focus-tracking guard.
///
/// Entering enables raw mode, bracketed paste, and focus tracking; dropping
/// restores them. The shell owns this lifecycle; the renderer only draws.
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        if let Err(error) =
            crossterm::execute!(io::stdout(), EnableBracketedPaste, EnableFocusChange)
        {
            let _ = terminal::disable_raw_mode();
            return Err(error);
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = crossterm::execute!(io::stdout(), DisableBracketedPaste, DisableFocusChange);
        let _ = terminal::disable_raw_mode();
    }
}

/// Owns the active terminal session's mode guard and input stream.
pub(crate) struct TerminalSession {
    _guard: TerminalGuard,
    inputs: EventStream,
}

impl TerminalSession {
    pub(crate) fn enter() -> io::Result<Self> {
        let guard = TerminalGuard::enter()?;
        Ok(Self {
            _guard: guard,
            inputs: EventStream::new(),
        })
    }

    pub(crate) async fn next_event(&mut self) -> Option<io::Result<Event>> {
        self.inputs.next().await
    }
}

/// Crossterm/stdout terminal backend used by the renderer's output sink.
pub(crate) struct CrosstermSurface {
    out: Stdout,
}

impl CrosstermSurface {
    pub(crate) fn new() -> Self {
        Self { out: io::stdout() }
    }
}

impl Default for CrosstermSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderSurface for CrosstermSurface {
    type Error = io::Error;

    fn size(&mut self) -> Result<Size, Self::Error> {
        let (cols, rows) = crossterm::terminal::size()?;
        Ok(Size { cols, rows })
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.out.write_all(bytes)
    }

    fn flush(&mut self) -> Result<(), Self::Error> {
        self.out.flush()
    }
}
