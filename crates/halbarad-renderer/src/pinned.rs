use std::error::Error as StdError;
use std::fmt;
use std::io::Write;

use halbarad_input::{LiveCursor, wrap_to_width};

use crate::terminal::Size;
use crate::traits::Terminal;
use crate::transcript::{DEFAULT_TRANSCRIPT_MAX_BYTES, DEFAULT_TRANSCRIPT_MAX_LINES, Transcript};
use crate::{BEGIN_SYNCHRONIZED_UPDATE, END_SYNCHRONIZED_UPDATE};

/// Default maximum number of newest logical transcript lines replayed on resize.
pub const DEFAULT_RESIZE_REPLAY_LINES: usize = 5_000;

const CLEAR_SCREEN_AND_SCROLLBACK: &[u8] = b"\x1b[r\x1b[2J\x1b[H\x1b[3J";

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
/// Finished logical lines are also retained in an app-owned transcript. A
/// terminal size change invalidates the terminal's reflowed layout; the next
/// render clears the screen and scrollback and replays the newest configured
/// logical transcript lines plus dock at the new geometry.
pub struct PinnedRenderer<T: Terminal> {
    terminal: T,
    size: Size,
    history_end: u16,
    live: Vec<String>,
    dock_rows: u16,
    dock_cursor: Option<LiveCursor>,
    transcript: Transcript,
    resize_replay_lines: usize,
    resize_pending: bool,
}

impl<T: Terminal> PinnedRenderer<T> {
    /// Create a pinned renderer and clear the visible screen.
    ///
    /// Scrollback is not cleared. The app must call this only after deciding to
    /// take over the main screen.
    pub fn new(terminal: T) -> Result<Self, PinnedError<T::Error>> {
        Self::with_limits(
            terminal,
            DEFAULT_TRANSCRIPT_MAX_LINES,
            DEFAULT_TRANSCRIPT_MAX_BYTES,
            DEFAULT_RESIZE_REPLAY_LINES,
        )
    }

    /// Create a pinned renderer with explicit logical-transcript retention
    /// limits and the default resize replay window.
    pub fn with_transcript_limits(
        terminal: T,
        max_lines: usize,
        max_bytes: usize,
    ) -> Result<Self, PinnedError<T::Error>> {
        Self::with_limits(terminal, max_lines, max_bytes, DEFAULT_RESIZE_REPLAY_LINES)
    }

    /// Create a pinned renderer with explicit transcript retention limits and
    /// resize replay window.
    ///
    /// `transcript_lines` and `transcript_max_bytes` bound retained logical
    /// lines. `resize_replay_lines` bounds how many of the newest logical lines
    /// are replayed on a resize; wrapped rows may exceed this.
    pub fn with_limits(
        terminal: T,
        transcript_lines: usize,
        transcript_max_bytes: usize,
        resize_replay_lines: usize,
    ) -> Result<Self, PinnedError<T::Error>> {
        Self::with_transcript(
            terminal,
            Transcript::new(transcript_lines, transcript_max_bytes),
            resize_replay_lines,
        )
    }

    fn with_transcript(
        mut terminal: T,
        transcript: Transcript,
        resize_replay_lines: usize,
    ) -> Result<Self, PinnedError<T::Error>> {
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
            transcript,
            resize_replay_lines,
            resize_pending: false,
        })
    }

    pub fn size(&self) -> Size {
        self.size
    }

    /// Access the app-owned logical transcript of finished history.
    pub fn transcript(&self) -> &Transcript {
        &self.transcript
    }

    /// Maximum number of newest logical transcript lines replayed on resize.
    pub fn resize_replay_lines(&self) -> usize {
        self.resize_replay_lines
    }

    /// Replace transcript retention limits and the resize replay window.
    ///
    /// Shrinking transcript limits evicts oldest retained lines immediately.
    /// The replay window applies to the next resize replay.
    pub fn set_limits(
        &mut self,
        transcript_lines: usize,
        transcript_max_bytes: usize,
        resize_replay_lines: usize,
    ) {
        self.transcript
            .set_limits(transcript_lines, transcript_max_bytes);
        self.resize_replay_lines = resize_replay_lines;
    }

    /// Set the terminal window title.
    pub fn set_title(&mut self, title: &str) -> Result<(), PinnedError<T::Error>> {
        self.terminal.set_title(title)?;
        Ok(())
    }

    /// Write a complete OSC sequence and flush it immediately.
    pub fn write_osc(&mut self, sequence: &str) -> Result<(), PinnedError<T::Error>> {
        self.terminal.write_all(sequence.as_bytes())?;
        self.terminal.flush()?;
        Ok(())
    }

    /// Re-read the terminal size and mark the layout for replay.
    ///
    /// No output is emitted here. The next history or live update clears the
    /// screen and scrollback, replays the newest resize-window logical
    /// transcript lines wrapped at the new width, and redraws the dock at the
    /// new bottom in one synchronized frame.
    pub fn refresh_size(&mut self) -> Result<(), PinnedError<T::Error>> {
        let size = self.terminal.size()?;
        if size != self.size {
            self.size = size;
            self.resize_pending = true;
        }
        Ok(())
    }

    /// Append final lines above the dock, scrolling finished rows into
    /// scrollback when the dock would otherwise overlap them.
    pub fn push_history(&mut self, lines: Vec<String>) -> Result<(), PinnedError<T::Error>> {
        if lines.is_empty() {
            return Ok(());
        }

        if self.resize_pending {
            let live = self.live.clone();
            let cursor = self.dock_cursor;
            self.transcript.extend(lines);
            return self.replay(live, cursor);
        }

        let limit = self.history_limit();
        if limit == 0 {
            return Err(PinnedError::NoHistorySpace);
        }

        let rows = self.wrap_lines(&lines);
        self.transcript.extend(lines);
        self.begin_frame()?;
        self.clear_dock()?;
        self.append_history_rows(&rows, limit)?;
        self.draw_dock()?;
        self.end_frame()
    }

    /// Append final lines and replace the live dock in one synchronized frame.
    ///
    /// The incoming dock determines the history limit before any history is
    /// written, so a shrinking dock cannot scroll a trailing blank into the old
    /// dock footprint.
    pub fn push_history_with_live(
        &mut self,
        lines: Vec<String>,
        live: Vec<String>,
        cursor: Option<LiveCursor>,
    ) -> Result<(), PinnedError<T::Error>> {
        let width = self.size.cols as usize;
        let height = dock_height(&live, width);

        if height > 0 && height >= self.size.rows as usize {
            return Err(PinnedError::DockTooTall {
                rows: height.min(u16::MAX as usize) as u16,
                terminal_rows: self.size.rows,
            });
        }

        let limit = self.size.rows.saturating_sub(height as u16);
        if !lines.is_empty() && limit == 0 {
            return Err(PinnedError::NoHistorySpace);
        }

        if self.resize_pending {
            self.transcript.extend(lines);
            return self.replay(live, cursor);
        }

        let rows = self.wrap_lines(&lines);
        self.transcript.extend(lines);
        self.begin_frame()?;
        self.clear_dock()?;
        self.scroll_for_dock(height)?;
        self.append_history_rows(&rows, limit)?;
        self.live = live;
        self.dock_rows = height as u16;
        self.dock_cursor = cursor;
        self.draw_dock()?;
        self.end_frame()
    }

    fn wrap_lines(&self, lines: &[String]) -> Vec<String> {
        let width = self.size.cols as usize;
        lines
            .iter()
            .flat_map(|line| wrap_to_width(line, width))
            .collect()
    }

    fn wrap_replay_lines(&self) -> Vec<String> {
        let width = self.size.cols as usize;
        let start = self
            .transcript
            .len()
            .saturating_sub(self.resize_replay_lines);
        self.transcript
            .lines()
            .skip(start)
            .flat_map(|line| wrap_to_width(line, width))
            .collect()
    }

    fn replay(
        &mut self,
        live: Vec<String>,
        cursor: Option<LiveCursor>,
    ) -> Result<(), PinnedError<T::Error>> {
        let width = self.size.cols as usize;
        let height = dock_height(&live, width);

        if height > 0 && height >= self.size.rows as usize {
            return Err(PinnedError::DockTooTall {
                rows: height.min(u16::MAX as usize) as u16,
                terminal_rows: self.size.rows,
            });
        }

        let limit = self.size.rows.saturating_sub(height as u16);
        let rows = self.wrap_replay_lines();
        if !rows.is_empty() && limit == 0 {
            return Err(PinnedError::NoHistorySpace);
        }

        self.begin_frame()?;
        self.terminal.write_all(CLEAR_SCREEN_AND_SCROLLBACK)?;
        self.history_end = 0;
        self.dock_rows = 0;
        self.dock_cursor = None;
        self.append_history_rows(&rows, limit)?;
        self.live = live;
        self.dock_rows = height as u16;
        self.dock_cursor = cursor;
        self.resize_pending = false;
        self.draw_dock()?;
        self.end_frame()
    }

    fn append_history_rows(
        &mut self,
        rows: &[String],
        limit: u16,
    ) -> Result<(), PinnedError<T::Error>> {
        if rows.is_empty() {
            return Ok(());
        }
        if limit == 0 {
            return Err(PinnedError::NoHistorySpace);
        }

        let mut offset = 0;
        let mut buffer = Vec::new();
        while offset < rows.len() {
            let chunk_len = (rows.len() - offset).min(limit as usize);
            let chunk = &rows[offset..offset + chunk_len];
            buffer.clear();

            let needed = self.history_end as u32 + chunk_len as u32;
            let scroll = needed.saturating_sub(limit as u32) as u16;
            if scroll > 0 {
                append_cursor(&mut buffer, self.size.rows, 1);
                append_scroll_lines(&mut buffer, scroll);
                self.history_end -= scroll;
            }

            append_cursor(&mut buffer, self.history_end + 1, 1);
            append_rows(&mut buffer, chunk);
            self.terminal.write_all(&buffer)?;
            self.history_end += chunk_len as u16;

            offset += chunk_len;
        }

        Ok(())
    }

    fn scroll_for_dock(&mut self, height: usize) -> Result<(), PinnedError<T::Error>> {
        if height > self.dock_rows as usize {
            let new_start = self.size.rows - height as u16 + 1;
            let delta = self.history_end.saturating_sub(new_start - 1);
            if delta > 0 {
                self.scroll_screen(delta)?;
                self.history_end -= delta;
            }
        }
        Ok(())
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

        if self.resize_pending {
            return self.replay(lines, cursor);
        }

        self.begin_frame()?;
        self.clear_dock()?;
        self.scroll_for_dock(height)?;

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

        let mut buffer = Vec::with_capacity(32);
        append_cursor(&mut buffer, self.size.rows - self.dock_rows + 1, 1);
        buffer.extend_from_slice(b"\x1b[0J");
        self.terminal.write_all(&buffer)?;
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

        let mut buffer = Vec::new();
        append_cursor(&mut buffer, start, 1);
        buffer.extend_from_slice(b"\x1b[0J");
        append_rows(&mut buffer, &rows);

        if let Some(cursor) = self.dock_cursor {
            let row = cursor.row.min(self.dock_rows - 1);
            let col = cursor.col.min(self.size.cols.saturating_sub(1));
            self.dock_cursor = Some(LiveCursor { row, col });
            append_cursor(&mut buffer, start + row, col + 1);
        }

        self.terminal.write_all(&buffer)?;
        Ok(())
    }

    fn scroll_screen(&mut self, rows: u16) -> Result<(), PinnedError<T::Error>> {
        if rows == 0 || self.size.rows == 0 {
            return Ok(());
        }

        let mut buffer = Vec::with_capacity(32 + rows as usize * 2);
        append_cursor(&mut buffer, self.size.rows, 1);
        append_scroll_lines(&mut buffer, rows);
        self.terminal.write_all(&buffer)?;
        Ok(())
    }
}

fn append_cursor(buffer: &mut Vec<u8>, row: u16, col: u16) {
    write!(buffer, "\x1b[{row};{col}H").expect("writing to Vec<u8> cannot fail");
}

fn append_rows(buffer: &mut Vec<u8>, rows: &[String]) {
    for (index, row) in rows.iter().enumerate() {
        buffer.extend_from_slice(row.as_bytes());
        if index + 1 < rows.len() {
            buffer.extend_from_slice(b"\r\n");
        }
    }
}

fn append_scroll_lines(buffer: &mut Vec<u8>, rows: u16) {
    for _ in 0..rows {
        buffer.extend_from_slice(b"\r\n");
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

        renderer.push_history(vec!["one".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("\x1b[1;1Hone"));

        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("\x1b[10;1H\x1b[0Jdock"));

        renderer.push_history(vec!["two".to_owned()]).unwrap();
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[10;1H\x1b[0J\x1b[2;1Htwo\x1b[10;1H\x1b[0Jdock")
        );
    }

    #[test]
    fn sets_a_sanitized_window_title() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.terminal.take();

        renderer.set_title("Halbarad \u{2694}\x07\x1b").unwrap();
        assert_eq!(renderer.terminal.take(), "\x1b]0;Halbarad \u{2694}\x07");
    }

    #[test]
    fn writes_and_flushes_osc_sequences() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.terminal.take();
        renderer.terminal.flushes = 0;

        renderer.write_osc("\x1b]9;hello\x1b\\").unwrap();
        assert_eq!(renderer.terminal.take(), "\x1b]9;hello\x1b\\");
        assert_eq!(renderer.terminal.flushes, 1);
    }

    #[test]
    fn wraps_history_rows_before_counting_them() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(5, 8)).unwrap();
        renderer.terminal.take();

        renderer.push_history(vec!["abcdef".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("\x1b[1;1Habcde\r\nf"));
    }

    #[test]
    fn growing_dock_scrolls_history_before_drawing_dock() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.terminal.take();

        let history = (0..8).map(|index| format!("h{index}")).collect::<Vec<_>>();
        renderer.push_history(history).unwrap();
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
            .push_history(vec!["\x1b[31mabcdef\x1b[0m".to_owned()])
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
        renderer.push_history(vec![link.to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame(&format!("\x1b[1;1H{link}")));
    }

    #[test]
    fn refresh_size_defers_output_until_replay() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(10, 6)).unwrap();
        renderer.terminal.take();

        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        renderer.terminal.take();

        renderer.terminal.size = Size { cols: 20, rows: 10 };
        renderer.refresh_size().unwrap();

        assert_eq!(renderer.size(), Size { cols: 20, rows: 10 });
        assert_eq!(renderer.terminal.take(), "");

        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        assert_eq!(renderer.history_end, 1);
        assert_eq!(renderer.dock_rows, 1);
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1Hone\x1b[10;1H\x1b[0Jdock")
        );
    }

    #[test]
    fn replay_rewraps_styled_transcript_and_preserves_logical_lines() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(10, 6)).unwrap();
        renderer.terminal.take();

        let styled = "\x1b[31mabcdef\x1b[0m";
        renderer.push_history(vec![styled.to_owned()]).unwrap();
        renderer.set_live(vec!["x".to_owned()]).unwrap();
        renderer.terminal.take();

        renderer.terminal.size = Size { cols: 5, rows: 6 };
        renderer.refresh_size().unwrap();
        renderer.set_live(vec!["x".to_owned()]).unwrap();

        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1H\x1b[31mabcde\r\nf\x1b[0m\x1b[6;1H\x1b[0Jx")
        );
        assert_eq!(
            renderer.transcript().lines().collect::<Vec<_>>(),
            vec![styled]
        );
        assert_eq!(renderer.history_end, 2);
        assert_eq!(renderer.dock_rows, 1);
    }

    #[test]
    fn replay_on_height_only_resize_rebuilds_layout() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.terminal.take();

        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        renderer.terminal.take();

        renderer.terminal.size = Size { cols: 20, rows: 6 };
        renderer.refresh_size().unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();

        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1Hone\x1b[6;1H\x1b[0Jdock")
        );
        assert_eq!(renderer.history_end, 1);
        assert_eq!(renderer.dock_rows, 1);
    }

    #[test]
    fn replay_preserves_osc8_hyperlinks() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 6)).unwrap();
        renderer.terminal.take();

        let link = "\x1b]8;;https://example.com\x07link\x1b]8;;\x07";
        renderer.push_history(vec![link.to_owned()]).unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        renderer.terminal.take();

        renderer.terminal.size = Size { cols: 20, rows: 10 };
        renderer.refresh_size().unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();

        assert_eq!(
            renderer.terminal.take(),
            frame(&format!(
                "\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1H{link}\x1b[10;1H\x1b[0Jdock"
            ))
        );
    }

    #[test]
    fn replay_retains_history_that_scrolled_into_native_scrollback() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(10, 4)).unwrap();
        renderer.terminal.take();

        let history = (0..10).map(|index| format!("h{index}")).collect::<Vec<_>>();
        renderer.push_history(history).unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        renderer.terminal.take();
        assert_eq!(renderer.transcript().len(), 10);

        renderer.terminal.size = Size { cols: 20, rows: 8 };
        renderer.refresh_size().unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();

        let output = renderer.terminal.take();
        assert!(output.contains("\x1b[r\x1b[2J\x1b[H\x1b[3J"));
        for index in 0..10 {
            assert_eq!(output.matches(&format!("h{index}")).count(), 1);
        }
        assert_eq!(renderer.history_end, 7);
        assert_eq!(renderer.transcript().len(), 10);
    }

    #[test]
    fn replay_places_cursor_inside_new_dock() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(10, 6)).unwrap();
        renderer.terminal.take();

        renderer
            .set_live_with_cursor(vec!["compose".to_owned()], LiveCursor { row: 0, col: 3 })
            .unwrap();
        renderer.terminal.take();

        renderer.terminal.size = Size { cols: 20, rows: 10 };
        renderer.refresh_size().unwrap();
        renderer
            .set_live_with_cursor(vec!["compose".to_owned()], LiveCursor { row: 0, col: 3 })
            .unwrap();

        assert_eq!(renderer.history_end, 0);
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[10;1H\x1b[0Jcompose\x1b[10;4H")
        );
    }

    #[test]
    fn pending_resize_rejects_a_dock_that_no_longer_fits() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(10, 4)).unwrap();
        renderer.terminal.take();
        renderer
            .set_live(vec!["one".to_owned(), "two".to_owned()])
            .unwrap();

        renderer.terminal.size = Size { cols: 10, rows: 2 };
        renderer.refresh_size().unwrap();
        assert!(matches!(
            renderer.set_live(vec!["one".to_owned(), "two".to_owned()]),
            Err(PinnedError::DockTooTall {
                rows: 2,
                terminal_rows: 2
            })
        ));
    }

    #[test]
    fn push_history_while_resize_pending_replays_existing_dock() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(10, 6)).unwrap();
        renderer.terminal.take();

        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer
            .set_live_with_cursor(vec!["dock".to_owned()], LiveCursor { row: 0, col: 2 })
            .unwrap();
        renderer.terminal.take();

        renderer.terminal.size = Size { cols: 20, rows: 10 };
        renderer.refresh_size().unwrap();
        renderer.push_history(vec!["two".to_owned()]).unwrap();

        assert_eq!(renderer.history_end, 2);
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1Hone\r\ntwo\x1b[10;1H\x1b[0Jdock\x1b[10;3H")
        );
    }

    #[test]
    fn custom_transcript_limits_control_retention() {
        let mut renderer =
            PinnedRenderer::with_transcript_limits(MockTerminal::new(20, 10), 3, 100).unwrap();
        renderer.terminal.take();
        renderer
            .push_history(
                ["a", "b", "c", "d"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            )
            .unwrap();

        assert_eq!(
            renderer.transcript().lines().collect::<Vec<_>>(),
            vec!["b", "c", "d"]
        );
    }

    #[test]
    fn resize_replay_window_counts_logical_lines_before_wrapping() {
        let mut renderer =
            PinnedRenderer::with_limits(MockTerminal::new(10, 8), 10, 1000, 2).unwrap();
        renderer.terminal.take();
        renderer
            .push_history(vec![
                "old".to_owned(),
                "abcdefgh".to_owned(),
                "tail".to_owned(),
            ])
            .unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        renderer.terminal.take();

        renderer.terminal.size = Size { cols: 4, rows: 8 };
        renderer.refresh_size().unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();

        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1Habcd\r\nefgh\r\ntail\x1b[8;1H\x1b[0Jdock")
        );
        assert_eq!(renderer.history_end, 3);
        assert_eq!(renderer.transcript().len(), 3);
        assert_eq!(
            renderer.transcript().lines().collect::<Vec<_>>(),
            vec!["old", "abcdefgh", "tail"]
        );
    }

    #[test]
    fn set_limits_updates_retention_and_replay_window() {
        let mut renderer =
            PinnedRenderer::with_limits(MockTerminal::new(10, 6), 10, 1000, 3).unwrap();
        renderer.terminal.take();
        renderer
            .push_history(
                ["one", "two", "three", "four"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            )
            .unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        renderer.terminal.take();

        renderer.set_limits(2, 1000, 1);
        assert_eq!(renderer.resize_replay_lines(), 1);
        assert_eq!(
            renderer.transcript().lines().collect::<Vec<_>>(),
            vec!["three", "four"]
        );

        renderer.terminal.size = Size { cols: 20, rows: 8 };
        renderer.refresh_size().unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();

        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1Hfour\x1b[8;1H\x1b[0Jdock")
        );
        assert_eq!(renderer.history_end, 1);
        assert_eq!(renderer.transcript().len(), 2);
    }

    #[test]
    fn zero_replay_window_redraws_only_the_dock_on_resize() {
        let mut renderer =
            PinnedRenderer::with_limits(MockTerminal::new(10, 6), 10, 1000, 0).unwrap();
        renderer.terminal.take();
        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        renderer.terminal.take();

        renderer.terminal.size = Size { cols: 20, rows: 8 };
        renderer.refresh_size().unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();

        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[8;1H\x1b[0Jdock")
        );
        assert_eq!(renderer.history_end, 0);
        assert_eq!(renderer.transcript().len(), 1);
    }

    #[test]
    fn normal_output_never_clears_scrollback_without_a_resize() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 6)).unwrap();
        let startup = renderer.terminal.take();
        assert_eq!(startup, "\x1b[r\x1b[2J\x1b[H");
        assert!(!startup.contains("\x1b[3J"));

        renderer
            .push_history(vec!["one".to_owned(), "two".to_owned()])
            .unwrap();
        renderer
            .set_live_with_cursor(vec!["dock".to_owned()], LiveCursor { row: 0, col: 2 })
            .unwrap();
        renderer
            .push_history_with_live(vec!["three".to_owned()], vec!["dock2".to_owned()], None)
            .unwrap();
        renderer.set_live(vec!["compose".to_owned()]).unwrap();

        let output = renderer.terminal.take();
        assert!(!output.contains("\x1b[3J"), "{output:?}");
        assert!(!output.contains("\x1b[2J"), "{output:?}");
        assert_eq!(renderer.transcript().len(), 3);
    }

    #[test]
    fn unchanged_resize_is_a_noop_and_preserves_scrollback() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.terminal.take();
        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        renderer.terminal.take();

        renderer.refresh_size().unwrap();
        assert_eq!(renderer.terminal.take(), "");

        renderer.set_live(vec!["next".to_owned()]).unwrap();
        let output = renderer.terminal.take();
        assert_eq!(output, frame("\x1b[10;1H\x1b[0J\x1b[10;1H\x1b[0Jnext"));
        assert!(!output.contains("\x1b[3J"), "{output:?}");
        assert!(!output.contains("\x1b[2J"), "{output:?}");
    }

    #[test]
    fn transcript_records_finished_lines_but_not_live_dock() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.terminal.take();

        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.set_live(vec!["compose".to_owned()]).unwrap();
        renderer.push_history(vec!["two".to_owned()]).unwrap();

        assert_eq!(
            renderer.transcript().lines().collect::<Vec<_>>(),
            vec!["one", "two"]
        );
        assert_eq!(
            renderer.transcript().snapshot().lines(),
            &["one".to_owned(), "two".to_owned()][..]
        );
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

    #[test]
    fn shrinking_dock_appends_blank_without_scrolling_history() {
        let mut renderer = PinnedRenderer::new(MockTerminal::new(20, 10)).unwrap();
        let history = (0..8).map(|index| format!("h{index}")).collect::<Vec<_>>();
        renderer.push_history(history).unwrap();
        renderer
            .set_live(vec![String::new(), "rule".to_owned()])
            .unwrap();
        renderer.terminal.take();

        renderer
            .push_history_with_live(vec![String::new()], vec!["rule".to_owned()], None)
            .unwrap();

        assert_eq!(renderer.history_end, 9);
        assert_eq!(renderer.dock_rows, 1);
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[9;1H\x1b[0J\x1b[9;1H\x1b[10;1H\x1b[0Jrule")
        );
    }
}
