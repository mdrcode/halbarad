use std::error::Error as StdError;
use std::fmt;
use std::io::Write;

use halbarad_input::{LiveCursor, wrap_to_width};
use halbarad_transcript::{LineId, Transcript, TranscriptCommit, TranscriptLine};

use crate::terminal::Size;
use crate::traits::Terminal;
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
/// The app owns committed transcript history. A terminal size change
/// invalidates the terminal's reflowed layout; the next render clears the
/// screen and scrollback and replays the newest configured logical transcript
/// lines from the borrowed transcript plus dock at the new geometry.
pub struct PinnedRenderer<T: Terminal> {
    terminal: T,
    size: Size,
    history_end: u16,
    live: Vec<String>,
    dock_rows: u16,
    dock_cursor: Option<LiveCursor>,
    resize_replay_lines: usize,
    resize_pending: bool,
    rendered_through: Option<LineId>,
}

impl<T: Terminal> PinnedRenderer<T> {
    /// Create a pinned renderer and clear the visible screen.
    ///
    /// Scrollback is not cleared. The app must call this only after deciding to
    /// take over the main screen.
    pub fn new(terminal: T) -> Result<Self, PinnedError<T::Error>> {
        Self::with_replay_window(terminal, DEFAULT_RESIZE_REPLAY_LINES)
    }

    /// Create a pinned renderer with an explicit resize replay window.
    pub fn with_replay_window(
        mut terminal: T,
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
            resize_replay_lines,
            resize_pending: false,
            rendered_through: None,
        })
    }

    pub fn size(&self) -> Size {
        self.size
    }

    /// Maximum number of newest logical transcript lines replayed on resize.
    pub fn resize_replay_lines(&self) -> usize {
        self.resize_replay_lines
    }

    /// Replace the resize replay window for the next resize replay.
    pub fn set_replay_window(&mut self, resize_replay_lines: usize) {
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
    /// No output is emitted here. The next presentation or live update clears
    /// the screen and scrollback, replays the newest resize-window logical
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

    /// Present the committed delta above the dock, or replay retained history
    /// when a resize is pending.
    ///
    /// The transcript has already bound `committed` to permanent IDs and
    /// applied retention. This renderer updates its projection from that
    /// committed delta, catches up any missed retained lines, or replays the
    /// retained transcript after a resize. Commit outcomes include lines that
    /// retention immediately evicted, so live output is not hidden by
    /// `transcript_lines = 0` or an oversized line.
    pub fn present(
        &mut self,
        transcript: &Transcript,
        committed: &TranscriptCommit,
        live: Vec<String>,
        cursor: Option<LiveCursor>,
    ) -> Result<(), PinnedError<T::Error>> {
        if committed.is_empty() {
            return self.replace_live(transcript, live, cursor);
        }
        if self.resize_pending {
            return self.replay(transcript, live, cursor);
        }

        let first = committed
            .first_id()
            .expect("non-empty commit has a first line ID");
        let mut lines: Vec<&TranscriptLine> = Vec::new();
        match self.rendered_through {
            Some(last) => {
                lines.extend(
                    transcript
                        .lines()
                        .filter(|line| line.id().is_some_and(|id| id > last && id < first)),
                );
            }
            None => {
                let prior_count = transcript
                    .lines()
                    .filter(|line| line.id().is_some_and(|id| id < first))
                    .count();
                let skip = prior_count.saturating_sub(self.resize_replay_lines);
                lines.extend(
                    transcript
                        .lines()
                        .filter(|line| line.id().is_some_and(|id| id < first))
                        .skip(skip),
                );
            }
        }
        lines.extend(committed.lines());
        self.paint_lines_with_live(&lines, live, cursor)?;
        self.rendered_through = committed.last_id();
        Ok(())
    }

    fn paint_lines_with_live<'a>(
        &mut self,
        lines: &[&'a TranscriptLine],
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

        let rows = self.wrap_lines(lines.iter().copied());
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

    fn wrap_lines<'a>(&self, lines: impl IntoIterator<Item = &'a TranscriptLine>) -> Vec<String> {
        let width = self.size.cols as usize;
        lines
            .into_iter()
            .flat_map(|line| wrap_to_width(line.text(), width))
            .collect()
    }

    fn wrap_replay_lines(&self, transcript: &Transcript) -> Vec<String> {
        let start = transcript.len().saturating_sub(self.resize_replay_lines);
        self.wrap_lines(transcript.lines().skip(start))
    }

    fn replay(
        &mut self,
        transcript: &Transcript,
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
        let rows = self.wrap_replay_lines(transcript);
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
        self.end_frame()?;
        self.rendered_through = transcript.last_id();
        Ok(())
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
    pub fn set_live(
        &mut self,
        transcript: &Transcript,
        lines: Vec<String>,
    ) -> Result<(), PinnedError<T::Error>> {
        self.replace_live(transcript, lines, None)
    }

    /// Replace the live dock and place the cursor relative to its wrapped rows.
    pub fn set_live_with_cursor(
        &mut self,
        transcript: &Transcript,
        lines: Vec<String>,
        cursor: LiveCursor,
    ) -> Result<(), PinnedError<T::Error>> {
        self.replace_live(transcript, lines, Some(cursor))
    }

    /// Remove the live dock. Finished history remains.
    pub fn clear_live(&mut self, transcript: &Transcript) -> Result<(), PinnedError<T::Error>> {
        self.replace_live(transcript, Vec::new(), None)
    }

    fn replace_live(
        &mut self,
        transcript: &Transcript,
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
            return self.replay(transcript, lines, cursor);
        }

        let catch_up: Vec<&TranscriptLine> = match self.rendered_through {
            Some(last) => transcript
                .lines()
                .filter(|line| line.id().is_some_and(|id| id > last))
                .collect(),
            None => {
                let retained = transcript.lines().count();
                let skip = retained.saturating_sub(self.resize_replay_lines);
                transcript.lines().skip(skip).collect()
            }
        };
        if !catch_up.is_empty() {
            self.paint_lines_with_live(&catch_up, lines, cursor)?;
            self.rendered_through = transcript.last_id();
            return Ok(());
        }
        if transcript.last_id() > self.rendered_through {
            self.rendered_through = transcript.last_id();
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

    use halbarad_transcript::{LineKind, TranscriptLine};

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

    struct TestRenderer {
        renderer: PinnedRenderer<MockTerminal>,
        transcript: Transcript,
    }

    impl TestRenderer {
        fn new(terminal: MockTerminal) -> Result<Self, PinnedError<Infallible>> {
            Ok(Self {
                renderer: PinnedRenderer::new(terminal)?,
                transcript: Transcript::default(),
            })
        }

        fn with_transcript_limits(
            terminal: MockTerminal,
            max_lines: usize,
            max_bytes: usize,
        ) -> Self {
            Self {
                renderer: PinnedRenderer::new(terminal).unwrap(),
                transcript: Transcript::new(max_lines, max_bytes),
            }
        }

        fn with_limits(
            terminal: MockTerminal,
            max_lines: usize,
            max_bytes: usize,
            resize_replay_lines: usize,
        ) -> Self {
            Self {
                renderer: PinnedRenderer::with_replay_window(terminal, resize_replay_lines)
                    .unwrap(),
                transcript: Transcript::new(max_lines, max_bytes),
            }
        }

        fn transcript(&self) -> &Transcript {
            &self.transcript
        }

        fn set_limits(&mut self, max_lines: usize, max_bytes: usize, replay_lines: usize) {
            self.transcript.set_limits(max_lines, max_bytes);
            self.renderer.set_replay_window(replay_lines);
        }

        fn push_history(&mut self, lines: Vec<String>) -> Result<(), PinnedError<Infallible>> {
            let lines = lines
                .into_iter()
                .map(|text| TranscriptLine::new(text, LineKind::ServerOutput))
                .collect::<Vec<_>>();
            let committed = self.transcript.commit(lines).unwrap();
            let live = self.renderer.live.clone();
            let cursor = self.renderer.dock_cursor;
            self.renderer
                .present(&self.transcript, &committed, live, cursor)
        }

        fn push_history_with_live(
            &mut self,
            lines: Vec<String>,
            live: Vec<String>,
            cursor: Option<LiveCursor>,
        ) -> Result<(), PinnedError<Infallible>> {
            let lines = lines
                .into_iter()
                .map(|text| TranscriptLine::new(text, LineKind::ServerOutput))
                .collect::<Vec<_>>();
            let committed = self.transcript.commit(lines).unwrap();
            self.renderer
                .present(&self.transcript, &committed, live, cursor)
        }

        fn set_live(&mut self, lines: Vec<String>) -> Result<(), PinnedError<Infallible>> {
            self.renderer.set_live(&self.transcript, lines)
        }

        fn set_live_with_cursor(
            &mut self,
            lines: Vec<String>,
            cursor: LiveCursor,
        ) -> Result<(), PinnedError<Infallible>> {
            self.renderer
                .set_live_with_cursor(&self.transcript, lines, cursor)
        }
    }

    impl std::ops::Deref for TestRenderer {
        type Target = PinnedRenderer<MockTerminal>;

        fn deref(&self) -> &Self::Target {
            &self.renderer
        }
    }

    impl std::ops::DerefMut for TestRenderer {
        fn deref_mut(&mut self) -> &mut Self::Target {
            &mut self.renderer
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
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 10)).unwrap();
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
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.terminal.take();

        renderer.set_title("Halbarad \u{2694}\x07\x1b").unwrap();
        assert_eq!(renderer.terminal.take(), "\x1b]0;Halbarad \u{2694}\x07");
    }

    #[test]
    fn writes_and_flushes_osc_sequences() {
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.terminal.take();
        renderer.terminal.flushes = 0;

        renderer.write_osc("\x1b]9;hello\x1b\\").unwrap();
        assert_eq!(renderer.terminal.take(), "\x1b]9;hello\x1b\\");
        assert_eq!(renderer.terminal.flushes, 1);
    }

    #[test]
    fn wraps_history_rows_before_counting_them() {
        let mut renderer = TestRenderer::new(MockTerminal::new(5, 8)).unwrap();
        renderer.terminal.take();

        renderer.push_history(vec!["abcdef".to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame("\x1b[1;1Habcde\r\nf"));
    }

    #[test]
    fn growing_dock_scrolls_history_before_drawing_dock() {
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 10)).unwrap();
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
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 10)).unwrap();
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
        let mut renderer = TestRenderer::new(MockTerminal::new(5, 8)).unwrap();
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
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 8)).unwrap();
        renderer.terminal.take();

        let link = "\x1b]8;;https://example.com\x07link\x1b]8;;\x07";
        renderer.push_history(vec![link.to_owned()]).unwrap();
        assert_eq!(renderer.terminal.take(), frame(&format!("\x1b[1;1H{link}")));
    }

    #[test]
    fn refresh_size_defers_output_until_replay() {
        let mut renderer = TestRenderer::new(MockTerminal::new(10, 6)).unwrap();
        renderer.terminal.take();

        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        renderer.terminal.take();

        assert!(!renderer.resize_pending);
        renderer.terminal.size = Size { cols: 20, rows: 10 };
        renderer.refresh_size().unwrap();
        assert!(renderer.resize_pending);

        assert_eq!(renderer.size(), Size { cols: 20, rows: 10 });
        assert_eq!(renderer.terminal.take(), "");

        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        assert!(!renderer.resize_pending);
        assert_eq!(renderer.history_end, 1);
        assert_eq!(renderer.dock_rows, 1);
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1Hone\x1b[10;1H\x1b[0Jdock")
        );
    }

    #[test]
    fn replay_rewraps_styled_transcript_and_preserves_logical_lines() {
        let mut renderer = TestRenderer::new(MockTerminal::new(10, 6)).unwrap();
        renderer.terminal.take();

        let styled = "\x1b[31mabcdef\x1b[0m";
        renderer.push_history(vec![styled.to_owned()]).unwrap();
        renderer.set_live(vec!["x".to_owned()]).unwrap();
        renderer.terminal.take();
        let before_replay = renderer.transcript().snapshot();

        renderer.terminal.size = Size { cols: 5, rows: 6 };
        renderer.refresh_size().unwrap();
        renderer.set_live(vec!["x".to_owned()]).unwrap();

        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1H\x1b[31mabcde\r\nf\x1b[0m\x1b[6;1H\x1b[0Jx")
        );
        assert_eq!(
            renderer
                .transcript()
                .lines()
                .map(TranscriptLine::text)
                .collect::<Vec<_>>(),
            vec![styled]
        );
        assert_eq!(renderer.transcript().snapshot(), before_replay);
        assert_eq!(renderer.history_end, 2);
        assert_eq!(renderer.dock_rows, 1);
    }

    #[test]
    fn replay_on_height_only_resize_rebuilds_layout() {
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 10)).unwrap();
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
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 6)).unwrap();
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
        let mut renderer = TestRenderer::new(MockTerminal::new(10, 4)).unwrap();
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
        let mut renderer = TestRenderer::new(MockTerminal::new(10, 6)).unwrap();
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
        let mut renderer = TestRenderer::new(MockTerminal::new(10, 4)).unwrap();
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
        let mut renderer = TestRenderer::new(MockTerminal::new(10, 6)).unwrap();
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
        let mut renderer = TestRenderer::with_transcript_limits(MockTerminal::new(20, 10), 3, 100);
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
            renderer
                .transcript()
                .lines()
                .map(TranscriptLine::text)
                .collect::<Vec<_>>(),
            vec!["b", "c", "d"]
        );
    }

    #[test]
    fn resize_replay_window_counts_logical_lines_before_wrapping() {
        let mut renderer = TestRenderer::with_limits(MockTerminal::new(10, 8), 10, 1000, 2);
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
            renderer
                .transcript()
                .lines()
                .map(TranscriptLine::text)
                .collect::<Vec<_>>(),
            vec!["old", "abcdefgh", "tail"]
        );
    }

    #[test]
    fn set_limits_updates_retention_and_replay_window() {
        let mut renderer = TestRenderer::with_limits(MockTerminal::new(10, 6), 10, 1000, 3);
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
            renderer
                .transcript()
                .lines()
                .map(TranscriptLine::text)
                .collect::<Vec<_>>(),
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
        let mut renderer = TestRenderer::with_limits(MockTerminal::new(10, 6), 10, 1000, 0);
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
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 6)).unwrap();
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
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 10)).unwrap();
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
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.terminal.take();

        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.set_live(vec!["compose".to_owned()]).unwrap();
        renderer.push_history(vec!["two".to_owned()]).unwrap();

        assert_eq!(
            renderer
                .transcript()
                .lines()
                .map(TranscriptLine::text)
                .collect::<Vec<_>>(),
            vec!["one", "two"]
        );
        let snapshot = renderer.transcript().snapshot();
        assert_eq!(
            snapshot
                .lines()
                .iter()
                .map(TranscriptLine::text)
                .collect::<Vec<_>>(),
            ["one", "two"]
        );
        assert!(
            snapshot
                .lines()
                .iter()
                .all(|line| { line.id().is_some() && line.timestamp().is_some() })
        );
    }

    #[test]
    fn transcript_retention_zero_still_renders_commit_delta() {
        let mut renderer = TestRenderer::with_transcript_limits(MockTerminal::new(20, 10), 0, 100);
        renderer.terminal.take();

        renderer.push_history(vec!["visible".to_owned()]).unwrap();

        assert_eq!(renderer.terminal.take(), frame("\x1b[1;1Hvisible"));
        assert!(renderer.transcript().is_empty());
        assert_eq!(renderer.transcript().last_id().map(LineId::get), Some(1));
    }

    #[test]
    fn live_update_catches_up_retained_lines_committed_without_present() {
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.terminal.take();

        let committed = renderer
            .transcript
            .commit([TranscriptLine::new("missed", LineKind::ServerOutput)])
            .unwrap();
        assert_eq!(committed.last_id().map(LineId::get), Some(1));

        renderer.set_live(vec!["dock".to_owned()]).unwrap();
        assert_eq!(
            renderer.terminal.take(),
            frame("\x1b[1;1Hmissed\x1b[10;1H\x1b[0Jdock")
        );
    }

    #[test]
    fn present_renders_missed_retained_lines_before_delta() {
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 10)).unwrap();
        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.terminal.take();

        renderer
            .transcript
            .commit([TranscriptLine::new("two", LineKind::ServerOutput)])
            .unwrap();
        renderer.push_history(vec!["three".to_owned()]).unwrap();

        assert_eq!(renderer.terminal.take(), frame("\x1b[2;1Htwo\r\nthree"));
    }

    #[test]
    fn rejects_dock_that_fills_the_screen() {
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 2)).unwrap();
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
        let mut renderer = TestRenderer::new(MockTerminal::new(20, 10)).unwrap();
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
