use std::io::{self, Stdout, Write};

use crate::traits::Terminal;

/// Terminal dimensions in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

/// Crossterm/stdout terminal backend.
pub struct CrosstermTerminal {
    out: Stdout,
}

impl CrosstermTerminal {
    pub fn new() -> Self {
        Self { out: io::stdout() }
    }
}

impl Default for CrosstermTerminal {
    fn default() -> Self {
        Self::new()
    }
}

impl Terminal for CrosstermTerminal {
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
