use std::error::Error as StdError;
use std::fmt;

use crate::renderer::LiveCursor;
use crate::terminal::{Size, Terminal};
use crate::text::wrap_to_width;
use crate::{BEGIN_SYNCHRONIZED_UPDATE, END_SYNCHRONIZED_UPDATE};

/// Errors from the pinned renderer.
#[derive(Debug)]
pub enum PinnedError<E> {
    Terminal(E),
    DockTooTall { rows: u16, terminal_rows: u16 },
    NoHistorySpace,
}

impl<E: fmt::Display> fmt::Display for PinnedError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Terminal(error) => write!(formatter, "terminal error: {error}"),
            Self::DockTooTall {
                rows,
                terminal_rows,
            } => write!(
                formatter,
                "live dock needs {rows} rows but terminal has {terminal_rows}"
            ),
            Self::NoHistorySpace => write!(formatter, "live dock leaves no history rows"),
        }
    }
}

impl<E: StdError + 'static> StdError for PinnedError<E> {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Terminal(error) => Some(error),
            _ => None,
        }
    }
}

impl<E> From<E> for PinnedError<E> {
    fn from(error: E) -> Self {
        Self::Terminal(error)
    }
}

/// Main-screen renderer with the live dock pinned to the bottom.
///
/// The visible screen is cleared once at construction. Finished history occupies
/// rows above the dock; the dock stays at the bottom and may grow upward. When
/// the dock grows into history, finished rows are scrolled off the top first, so
/// they go to native scrollback instead of being overwritten.
///
/// This slice is plain-text only and captures its initial terminal size.
pub struct PinnedRenderer<T: Terminal> {
    terminal: T,
    size: Size,
    history_end: u16,
    live: Vec<String>,
    dock_rows: u16,
    dock_cursor: Option<LiveCursor>,
}

impl<T: Terminal> PinnedRenderer<T> {
    /// Create a pinned renderer and clear the visible screen.
    ///
    /// Scrollback is not cleared. The app must call this only after deciding to
    /// take over the main screen.
    pub fn new(mut terminal: T) -> Result<Self, PinnedError<T::Error>> {
        let size = terminal.size()?;
        terminal.write_all(b"\x1b[r\x1b[2J\x1b[H")?;
        terminal.flush()?;

        Ok(Self {
            terminal,
            size,
            history_end: 0,
            live: Vec::new(),
            dock_rows: 0,
            dock_cursor: None,
        })
    }

    pub fn size(&self) -> Size {
        self.size
    }

    /// Append final lines above the dock, scrolling finished rows into
    /// scrollback when the dock would otherwise overlap them.
    pub fn push_history(&mut self, lines: &[String]) -> Result<(), PinnedError<T::Error>> {
        if lines.is_empty() {
            return Ok(());
        }

        let limit = self.history_limit();
        if limit == 0 {
            return Err(PinnedError::NoHistorySpace);
        }

        let width = self.size.cols as usize;
        let rows = lines
            .iter()
            .flat_map(|line| wrap_to_width(line, width))
            .collect::<Vec<_>>();

        self.begin_frame()?;
        self.clear_dock()?;

        let mut offset = 0;
        while offset < rows.len() {
            let chunk_len = (rows.len() - offset).min(limit as usize);
            let chunk = &rows[offset..offset + chunk_len];

            let needed = self.history_end as u32 + chunk_len as u32;
            let scroll = needed.saturating_sub(limit as u32) as u16;
            if scroll > 0 {
                self.scroll_screen(scroll)?;
                self.history_end -= scroll;
            }

            self.move_cursor(self.history_end + 1, 1)?;
            self.write_rows(chunk)?;
            self.history_end += chunk_len as u16;

            offset += chunk_len;
        }

        self.draw_dock()?;
        self.end_frame()
    }

    /// Replace the live dock and redraw it at the bottom.
    pub fn set_live(&mut self, lines: Vec<String>) -> Result<(), PinnedError<T::Error>> {
        self.replace_live(lines, None)
    }

    /// Replace the live dock and place the cursor relative to its wrapped rows.
    pub fn set_live_with_cursor(
        &mut self,
        lines: Vec<String>,
        cursor: LiveCursor,
    ) -> Result<(), PinnedError<T::Error>> {
        self.replace_live(lines, Some(cursor))
    }

    /// Remove the live dock. Finished history remains.
    pub fn clear_live(&mut self) -> Result<(), PinnedError<T::Error>> {
        self.replace_live(Vec::new(), None)
    }

    fn replace_live(
        &mut self,
        lines: Vec<String>,
        cursor: Option<LiveCursor>,
    ) -> Result<(), PinnedError<T::Error>> {
        let width = self.size.cols as usize;
        let height = dock_height(&lines, width);

        if height > 0 && height >= self.size.rows as usize {
            return Err(PinnedError::DockTooTall {
                rows: height.min(u16::MAX as usize) as u16,
                terminal_rows: self.size.rows,
            });
        }

        self.begin_frame()?;
        self.clear_dock()?;

        if height > self.dock_rows as usize {
            let new_start = self.size.rows - height as u16 + 1;
            let delta = self.history_end.saturating_sub(new_start - 1);
            if delta > 0 {
                self.scroll_screen(delta)?;
                self.history_end -= delta;
            }
        }

        self.live = lines;
        self.dock_rows = height as u16;
        self.dock_cursor = cursor;
        self.draw_dock()?;
        self.end_frame()
    }

    fn history_limit(&self) -> u16 {
        self.size.rows.saturating_sub(self.dock_rows)
    }

    fn begin_frame(&mut self) -> Result<(), PinnedError<T::Error>> {
        self.terminal.write_all(BEGIN_SYNCHRONIZED_UPDATE)?;
        Ok(())
    }

    fn end_frame(&mut self) -> Result<(), PinnedError<T::Error>> {
        self.terminal.write_all(END_SYNCHRONIZED_UPDATE)?;
        self.terminal.flush()?;
        Ok(())
    }

    fn clear_dock(&mut self) -> Result<(), PinnedError<T::Error>> {
        if self.dock_rows == 0 {
            return Ok(());
        }

        self.move_cursor(self.size.rows - self.dock_rows + 1, 1)?;
        self.terminal.write_all(b"\x1b[0J")?;
        Ok(())
    }

    fn draw_dock(&mut self) -> Result<(), PinnedError<T::Error>> {
        if self.dock_rows == 0 {
            return Ok(());
        }

        let width = self.size.cols as usize;
        let start = self.size.rows - self.dock_rows + 1;
        let rows = self
            .live
            .iter()
            .flat_map(|line| wrap_to_width(line, width))
            .collect::<Vec<_>>();

        self.move_cursor(start, 1)?;
        self.terminal.write_all(b"\x1b[0J")?;
        self.write_rows(&rows)?;

        if let Some(cursor) = self.dock_cursor {
            let row = cursor.row.min(self.dock_rows - 1);
            let col = cursor.col.min(self.size.cols.saturating_sub(1));
            self.dock_cursor = Some(LiveCursor { row, col });
            self.move_cursor(start + row, col + 1)?;
        }

        Ok(())
    }

    fn write_rows(&mut self, rows: &[String]) -> Result<(), PinnedError<T::Error>> {
        let mut bytes = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            bytes.extend_from_slice(row.as_bytes());
            if index + 1 < rows.len() {
                bytes.extend_from_slice(b"\r\n");
            }
        }
        self.terminal.write_all(&bytes)?;
        Ok(())
    }

    fn scroll_screen(&mut self, rows: u16) -> Result<(), PinnedError<T::Error>> {
        if rows == 0 || self.size.rows == 0 {
            return Ok(());
        }

        self.move_cursor(self.size.rows, 1)?;
        let mut bytes = Vec::with_capacity(rows as usize * 2);
        for _ in 0..rows {
            bytes.extend_from_slice(b"\r\n");
        }
        self.terminal.write_all(&bytes)?;
        Ok(())
    }

    fn move_cursor(&mut self, row: u16, col: u16) -> Result<(), PinnedError<T::Error>> {
        let bytes = format!("\x1b[{row};{col}H");
        self.terminal.write_all(bytes.as_bytes())?;
        Ok(())
    }
}

fn dock_height(lines: &[String], width: usize) -> usize {
    lines
        .iter()
        .map(|line| wrap_to_width(line, width).len())
        .sum()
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
    fn pins_dock_to_bottom_and_appends_above_it() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 10)).unwrap();
        assert_eq!(renderer.terminal.take(), "\x1b[r\x1b[2J\x1b[H");

        renderer.push_history(&["one".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("\x1b[1;1Hone"));

        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("\x1b[10;1H\x1b[0Jdock"));

        renderer.push_history(&["two".to_owned()]).unwrap();
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[10;1H\x1b[0J\x1b[2;1Htwo\x1b[10;1H\x1b[0Jdock")
        );
    }

    #[test]
    fn wraps_history_rows_before_counting_them() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(5, 8)).unwrap();
        renderer.terminal.take();

        renderer.push_history(&["abcdef".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("\x1b[1;1Habcde\r\nf"));
    }

    #[test]
    fn growing_dock_scrolls_history_before_drawing_dock() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.terminal.take();

        let history = (0..8).map(|index| format!("h{index}")).collect::<Vec<_>>();
        renderer.push_history(&history).unwrap();
        renderer.terminal.take();

        renderer.set_live(vec!["one".to_owned()]).unwrap();
        renderer.terminal.take();

        renderer
            .set_live(vec!["one".to_owned(), "two".to_owned(), "three".to_owned()])
            .unwrap();
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[10;1H\x1b[0J\x1b[10;1H\r\n\x1b[8;1H\x1b[0Jone\r\ntwo\r\nthree")
        );
    }

    #[test]
    fn places_cursor_inside_the_dock() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.terminal.take();

        renderer
            .set_live_with_cursor(
                vec!["alpha".to_owned(), "beta".to_owned()],
                LiveCursor { row: 0, col: 1 },
            )
            .unwrap();
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[9;1H\x1b[0Jalpha\r\nbeta\x1b[9;2H")
        );
    }

    #[test]
    fn preserves_sgr_across_wrapped_history() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(5, 8)).unwrap();
        renderer.terminal.take();

        renderer
            .push_history(&["\x1b[31mabcdef\x1b[0m".to_owned()])
            .unwrap();
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[1;1H\x1b[31mabcde\r\nf\x1b[0m")
        );
    }

    #[test]
    fn preserves_osc8_hyperlinks_in_history() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 8)).unwrap();
        renderer.terminal.take();

        let link = "\x1b]8;;https://example.com\x07link\x1b]8;;\x07";
        renderer.push_history(&[link.to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame(&format!("\x1b[1;1H{link}")));
    }

    #[test]
    fn rejects_dock_that_fills_the_screen() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 2)).unwrap();
        let error = renderer
            .set_live(vec!["one".to_owned(), "two".to_owned()])
            .unwrap_err();
        assert!(matches!(
            error,
            PinnedError::DockTooTall {
                rows: 2,
                terminal_rows: 2
            }
        ));
    }
}
