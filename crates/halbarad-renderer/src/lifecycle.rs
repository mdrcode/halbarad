use std::io;

use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange,
};
use crossterm::terminal;

/// Terminal raw-mode and bracketed-paste guard.
///
/// Entering enables raw mode and bracketed paste; dropping restores both.
pub struct TerminalGuard;

impl TerminalGuard {
    pub fn enter() -> io::Result<Self> {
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
