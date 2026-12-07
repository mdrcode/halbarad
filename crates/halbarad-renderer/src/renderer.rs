use crate::terminal::Size;
use crate::text::wrap_to_width;
use crate::traits::Terminal;
use crate::{BEGIN_SYNCHRONIZED_UPDATE, END_SYNCHRONIZED_UPDATE};

/// Cursor position relative to the rendered live tail.
///
/// `row` is the zero-based wrapped row within the live tail. `col` is a display
/// cell offset from the start of that row. Values are clamped to the live tail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveCursor {
    pub row: u16,
    pub col: u16,
}

/// Main-screen renderer with append-only history and a reflowable live tail.
///
/// History lines are final: once written, they are never redrawn and become
/// terminal scrollback. The live tail (composer, status, help, active output) is
/// the last rows of the rendered document and is cleared/redrawn in place.
///
/// This first slice is plain-text only; ANSI styling and width reflow for
/// finished history are not implemented yet. The caller must keep the live tail
/// shorter than the terminal.
pub struct Renderer<T: Terminal> {
    terminal: T,
    size: Size,
    live: Vec<String>,
    live_rows: u16,
    live_cursor: Option<LiveCursor>,
}

impl<T: Terminal> Renderer<T> {
    pub fn new(mut terminal: T) -> Result<Self, T::Error> {
        let size = terminal.size()?;
        Ok(Self {
            terminal,
            size,
            live: Vec::new(),
            live_rows: 0,
            live_cursor: None,
        })
    }

    pub fn size(&self) -> Size {
        self.size
    }

    /// Replace the live tail and redraw it in place.
    pub fn set_live(&mut self, lines: Vec<String>) -> Result<(), T::Error> {
        self.replace_live(lines, None)
    }

    /// Replace the live tail, redraw it, and place the terminal cursor at
    /// `cursor` relative to the wrapped live rows.
    pub fn set_live_with_cursor(
        &mut self,
        lines: Vec<String>,
        cursor: LiveCursor,
    ) -> Result<(), T::Error> {
        self.replace_live(lines, Some(cursor))
    }

    /// Append final lines above the live tail.
    pub fn push_history(&mut self, lines: &[String]) -> Result<(), T::Error> {
        if lines.is_empty() {
            return Ok(());
        }

        self.begin_frame()?;
        self.clear_live()?;

        let mut bytes = Vec::new();
        for line in lines {
            bytes.extend_from_slice(line.as_bytes());
            bytes.extend_from_slice(b"\r\n");
        }
        self.terminal.write_all(&bytes)?;

        self.draw_live()?;
        self.end_frame()
    }

    fn replace_live(
        &mut self,
        lines: Vec<String>,
        cursor: Option<LiveCursor>,
    ) -> Result<(), T::Error> {
        self.begin_frame()?;
        self.clear_live()?;
        self.live = lines;
        self.live_cursor = cursor;
        self.draw_live()?;
        self.end_frame()
    }

    fn begin_frame(&mut self) -> Result<(), T::Error> {
        self.terminal.write_all(BEGIN_SYNCHRONIZED_UPDATE)
    }

    fn end_frame(&mut self) -> Result<(), T::Error> {
        self.terminal.write_all(END_SYNCHRONIZED_UPDATE)?;
        self.terminal.flush()
    }

    fn clear_live(&mut self) -> Result<(), T::Error> {
        if self.live_rows == 0 {
            return Ok(());
        }

        let last_row = self.live_rows - 1;
        let current_row = self
            .live_cursor
            .map(|cursor| cursor.row.min(last_row))
            .unwrap_or(last_row);

        let mut bytes = Vec::new();
        if current_row > 0 {
            bytes.extend_from_slice(format!("\x1b[{current_row}A").as_bytes());
        }
        bytes.extend_from_slice(b"\r\x1b[0J");
        self.terminal.write_all(&bytes)?;
        self.live_rows = 0;
        Ok(())
    }

    fn draw_live(&mut self) -> Result<(), T::Error> {
        let width = self.size.cols as usize;
        let mut bytes = Vec::new();
        let mut rows = 0usize;

        for (index, line) in self.live.iter().enumerate() {
            let wrapped = wrap_to_width(line, width);
            for (row_index, row) in wrapped.iter().enumerate() {
                bytes.extend_from_slice(row.as_bytes());
                rows += 1;

                let last_row = index + 1 == self.live.len() && row_index + 1 == wrapped.len();
                if !last_row {
                    bytes.extend_from_slice(b"\r\n");
                }
            }
        }

        if !bytes.is_empty() {
            self.terminal.write_all(&bytes)?;
        }
        self.live_rows = rows.min(u16::MAX as usize) as u16;

        if self.live_rows == 0 {
            self.live_cursor = None;
        } else if let Some(cursor) = self.live_cursor {
            let clamped = LiveCursor {
                row: cursor.row.min(self.live_rows - 1),
                col: cursor.col.min(self.size.cols.saturating_sub(1)),
            };
            let up = self.live_rows - 1 - clamped.row;
            let mut movement = Vec::new();
            if up > 0 {
                movement.extend_from_slice(format!("\x1b[{up}A").as_bytes());
            }
            movement.push(b'\r');
            if clamped.col > 0 {
                movement.extend_from_slice(format!("\x1b[{}C", clamped.col).as_bytes());
            }
            self.terminal.write_all(&movement)?;
            self.live_cursor = Some(clamped);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use super::*;

    #[derive(Debug)]
    struct MockTerminal {
        size: Size,
        writes: Vec<u8>,
        flushes: usize,
    }

    impl MockTerminal {
        fn new(cols: u16, rows: u16) -> Self {
            Self {
                size: Size { cols, rows },
                writes: Vec::new(),
                flushes: 0,
            }
        }

        fn take(&mut self) -> String {
            String::from_utf8(std::mem::take(&mut self.writes)).unwrap()
        }
    }

    impl Terminal for MockTerminal {
        type Error = Infallible;

        fn size(&mut self) -> Result<Size, Self::Error> {
            Ok(self.size)
        }

        fn write_all(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
            self.writes.extend_from_slice(bytes);
            Ok(())
        }

        fn flush(&mut self) -> Result<(), Self::Error> {
            self.flushes += 1;
            Ok(())
        }
    }

    fn begin() -> &'static str {
        std::str::from_utf8(BEGIN_SYNCHRONIZED_UPDATE).unwrap()
    }

    fn end() -> &'static str {
        std::str::from_utf8(END_SYNCHRONIZED_UPDATE).unwrap()
    }

    fn frame(body: &str) -> String {
        format!("{}{}{}", begin(), body, end())
    }

    #[test]
    fn writes_history_and_redraws_live_tail() {
        let mut renderer = Renderer::new(MockTerminal::new(20, 8)).unwrap();

        renderer.push_history(&["one".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("one\r\n"));
        assert_eq!(renderer.terminal.flushes, 1);

        renderer
            .set_live(vec!["composer".to_owned(), "status".to_owned()])
            .unwrap();
        assert_eq!(renderer.terminal.take(), frame("composer\r\nstatus"));

        renderer
            .set_live(vec![
                "help".to_owned(),
                "composer".to_owned(),
                "status".to_owned(),
            ])
            .unwrap();
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[1A\r\x1b[0Jhelp\r\ncomposer\r\nstatus")
        );

        renderer.push_history(&["two".to_owned()]).unwrap();
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[2A\r\x1b[0Jtwo\r\nhelp\r\ncomposer\r\nstatus")
        );
    }

    #[test]
    fn shrinking_live_tail_clears_old_rows() {
        let mut renderer = Renderer::new(MockTerminal::new(20, 8)).unwrap();
        renderer
            .set_live(vec!["a".to_owned(), "b".to_owned()])
            .unwrap();
        renderer.terminal.take();

        renderer.set_live(vec!["c".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("\x1b[1A\r\x1b[0Jc"));
    }

    #[test]
    fn positions_cursor_and_preserves_it_across_history() {
        let mut renderer = Renderer::new(MockTerminal::new(20, 8)).unwrap();

        renderer
            .set_live_with_cursor(
                vec!["abc".to_owned(), "def".to_owned()],
                LiveCursor { row: 0, col: 1 },
            )
            .unwrap();
        assert_eq!(
            renderer.terminal.take(),
            frame("abc\r\ndef\x1b[1A\r\x1b[1C")
        );

        renderer.push_history(&["three".to_owned()]).unwrap();
        assert_eq!(
            renderer.terminal.take(),
            frame("\r\x1b[0Jthree\r\nabc\r\ndef\x1b[1A\r\x1b[1C")
        );

        renderer.set_live(vec!["x".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("\r\x1b[0Jx"));
    }

    #[test]
    fn clears_from_nonzero_cursor_row() {
        let mut renderer = Renderer::new(MockTerminal::new(20, 8)).unwrap();

        renderer
            .set_live_with_cursor(
                vec!["a".to_owned(), "b".to_owned()],
                LiveCursor { row: 1, col: 0 },
            )
            .unwrap();
        assert_eq!(renderer.terminal.take(), frame("a\r\nb\r"));

        renderer.set_live(vec!["c".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("\x1b[1A\r\x1b[0Jc"));
    }

    #[test]
    fn wraps_live_lines_and_counts_rows() {
        let mut renderer = Renderer::new(MockTerminal::new(3, 8)).unwrap();

        renderer.set_live(vec!["abcdef".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("abc\r\ndef"));

        renderer.set_live(vec!["x".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("\x1b[1A\r\x1b[0Jx"));
    }
}
