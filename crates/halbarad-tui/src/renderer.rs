use std::error::Error as StdError;
use std::fmt;
use std::io::Write;
use std::time::{Duration, Instant};

use halbarad_input::LiveCursor;
use halbarad_text::ansi;
use halbarad_text::{display_width, truncate_to_width, wrap_to_width};
use halbarad_transcript::{Annotation, LineId, Transcript, TranscriptLine};

use crate::size::Size;
use crate::surface::TerminalSurface;

/// Begin an atomic synchronized-output frame (`CSI ?2026h`).
pub const BEGIN_SYNCHRONIZED_UPDATE: &[u8] = b"\x1b[?2026h";
/// End an atomic synchronized-output frame (`CSI ?2026l`).
pub const END_SYNCHRONIZED_UPDATE: &[u8] = b"\x1b[?2026l";

/// Default maximum number of newest logical transcript lines replayed on resize.
pub const DEFAULT_RESIZE_REPLAY_LINES: usize = 5_000;

/// Time spent in terminal surface writes and flushes during the last frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SurfaceTimings {
    pub write: Duration,
    pub flush: Duration,
}

const CLEAR_SCREEN_AND_SCROLLBACK: &[u8] = b"\x1b[r\x1b[2J\x1b[H\x1b[3J";

/// Errors from the renderer.
#[derive(Debug)]
pub enum RenderError<E> {
    Surface(E),
    DockTooTall { rows: u16, terminal_rows: u16 },
    NoHistorySpace,
}

impl<E: fmt::Display> fmt::Display for RenderError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Surface(error) => write!(formatter, "surface error: {error}"),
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

impl<E: StdError + 'static> StdError for RenderError<E> {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Surface(error) => Some(error),
            _ => None,
        }
    }
}

impl<E> From<E> for RenderError<E> {
    fn from(error: E) -> Self {
        Self::Surface(error)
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
pub struct Renderer<T: TerminalSurface> {
    surface: T,
    size: Size,
    history_end: u16,
    dock_rows: u16,
    resize_replay_lines: usize,
    resize_pending: bool,
    rendered_through: Option<LineId>,
    surface_timings: SurfaceTimings,
    pending_surface_write: Duration,
    pending_surface_flush: Duration,
}

impl<T: TerminalSurface> Renderer<T> {
    /// Create a renderer and clear the visible screen.
    ///
    /// `resize_replay_lines` is the maximum number of newest logical transcript
    /// lines replayed on a resize. Scrollback is not cleared. The app must call
    /// this only after deciding to take over the main screen.
    pub fn new(mut surface: T, resize_replay_lines: usize) -> Result<Self, RenderError<T::Error>> {
        let size = surface.size()?;
        surface.write_all(b"\x1b[r\x1b[2J\x1b[H")?;
        surface.flush()?;
        Ok(Self {
            surface,
            size,
            history_end: 0,
            dock_rows: 0,
            resize_replay_lines,
            resize_pending: false,
            rendered_through: None,
            surface_timings: SurfaceTimings::default(),
            pending_surface_write: Duration::ZERO,
            pending_surface_flush: Duration::ZERO,
        })
    }

    /// Surface write and flush time accumulated during the last render call.
    pub fn last_surface_timings(&self) -> SurfaceTimings {
        self.surface_timings
    }

    pub fn size(&self) -> Size {
        self.size
    }

    /// Maximum number of newest logical transcript lines replayed on resize.
    pub fn resize_replay_lines(&self) -> usize {
        self.resize_replay_lines
    }

    /// Set the maximum number of newest logical transcript lines replayed on resize.
    pub fn set_replay_lines(&mut self, resize_replay_lines: usize) {
        self.resize_replay_lines = resize_replay_lines;
    }

    /// Number of terminal rows occupied by the last rendered dock.
    pub fn rendered_dock_rows(&self) -> usize {
        self.dock_rows as usize
    }

    /// Set the terminal window title.
    pub fn set_title(&mut self, title: &str) -> Result<(), RenderError<T::Error>> {
        self.surface.set_title(title)?;
        Ok(())
    }

    /// Write a complete OSC sequence and flush it immediately.
    pub fn write_osc(&mut self, sequence: &str) -> Result<(), RenderError<T::Error>> {
        self.surface.write_all(sequence.as_bytes())?;
        self.surface.flush()?;
        Ok(())
    }

    /// Re-read the terminal size and mark the layout for replay.
    ///
    /// No output is emitted here. The next render clears the screen and
    /// scrollback, replays the newest resize-window logical
    /// transcript lines wrapped at the new width, and redraws the dock at the
    /// new bottom in one synchronized frame.
    pub fn refresh_size(&mut self) -> Result<(), RenderError<T::Error>> {
        let size = self.surface.size()?;
        if size != self.size {
            self.size = size;
            self.resize_pending = true;
        }
        Ok(())
    }

    /// Render retained transcript updates plus the live dock.
    ///
    /// The renderer catches up any retained lines committed after its projection
    /// cursor, or replays retained history when a resize is pending. The
    /// transcript must already be committed; retention may evict older lines
    /// before they are rendered.
    pub fn render(
        &mut self,
        transcript: &Transcript,
        live: Vec<String>,
        cursor: Option<LiveCursor>,
    ) -> Result<(), RenderError<T::Error>> {
        self.pending_surface_write = Duration::ZERO;
        self.pending_surface_flush = Duration::ZERO;
        let result = self.render_inner(transcript, live, cursor);
        self.surface_timings = SurfaceTimings {
            write: self.pending_surface_write,
            flush: self.pending_surface_flush,
        };
        result
    }

    fn render_inner(
        &mut self,
        transcript: &Transcript,
        live: Vec<String>,
        cursor: Option<LiveCursor>,
    ) -> Result<(), RenderError<T::Error>> {
        let width = self.size.cols as usize;
        let dock = wrap_dock(&live, width);
        let height = dock.len();

        if height > 0 && height >= self.size.rows as usize {
            return Err(RenderError::DockTooTall {
                rows: height.min(u16::MAX as usize) as u16,
                terminal_rows: self.size.rows,
            });
        }

        if self.resize_pending {
            return self.replay(transcript, dock, cursor);
        }

        let catch_up: Vec<&TranscriptLine> = match self.rendered_through {
            Some(last) => transcript
                .lines()
                .filter(|line| line.id().is_some_and(|id| id > last))
                .collect(),
            None => transcript.lines().collect(),
        };
        if !catch_up.is_empty() {
            self.paint_lines_with_live(&catch_up, &dock, cursor)?;
            self.rendered_through = transcript.last_id();
            return Ok(());
        }
        if transcript.last_id() > self.rendered_through {
            self.rendered_through = transcript.last_id();
        }

        self.begin_frame()?;
        self.clear_dock()?;
        self.scroll_for_dock(height)?;

        self.dock_rows = height as u16;
        self.draw_dock(&dock, cursor)?;
        self.end_frame()
    }

    fn paint_lines_with_live(
        &mut self,
        lines: &[&TranscriptLine],
        dock: &[String],
        cursor: Option<LiveCursor>,
    ) -> Result<(), RenderError<T::Error>> {
        let height = dock.len();
        let limit = self.size.rows.saturating_sub(height as u16);
        if !lines.is_empty() && limit == 0 {
            return Err(RenderError::NoHistorySpace);
        }

        let rows = self.wrap_lines(lines.iter().copied());
        self.begin_frame()?;
        self.clear_dock()?;
        self.scroll_for_dock(height)?;
        self.append_history_rows(&rows, limit)?;
        self.dock_rows = height as u16;
        self.draw_dock(dock, cursor)?;
        self.end_frame()
    }

    fn wrap_lines<'a>(&self, lines: impl IntoIterator<Item = &'a TranscriptLine>) -> Vec<String> {
        let width = self.size.cols as usize;
        lines
            .into_iter()
            .flat_map(|line| wrap_annotated_line(line, width))
            .collect()
    }

    fn wrap_replay_lines(&self, transcript: &Transcript) -> Vec<String> {
        let start = transcript.len().saturating_sub(self.resize_replay_lines);
        self.wrap_lines(transcript.lines().skip(start))
    }

    fn replay(
        &mut self,
        transcript: &Transcript,
        dock: Vec<String>,
        cursor: Option<LiveCursor>,
    ) -> Result<(), RenderError<T::Error>> {
        let height = dock.len();
        let limit = self.size.rows.saturating_sub(height as u16);
        let rows = self.wrap_replay_lines(transcript);
        if !rows.is_empty() && limit == 0 {
            return Err(RenderError::NoHistorySpace);
        }

        self.begin_frame()?;
        self.write_surface(CLEAR_SCREEN_AND_SCROLLBACK)?;
        self.history_end = 0;
        self.dock_rows = 0;
        self.append_history_rows(&rows, limit)?;
        self.dock_rows = height as u16;
        self.resize_pending = false;
        self.draw_dock(&dock, cursor)?;
        self.end_frame()?;
        self.rendered_through = transcript.last_id();
        Ok(())
    }

    fn append_history_rows(
        &mut self,
        rows: &[String],
        limit: u16,
    ) -> Result<(), RenderError<T::Error>> {
        if rows.is_empty() {
            return Ok(());
        }
        if limit == 0 {
            return Err(RenderError::NoHistorySpace);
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
            self.write_surface(&buffer)?;
            self.history_end += chunk_len as u16;

            offset += chunk_len;
        }

        Ok(())
    }

    fn scroll_for_dock(&mut self, height: usize) -> Result<(), RenderError<T::Error>> {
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

    fn write_surface(&mut self, bytes: &[u8]) -> Result<(), RenderError<T::Error>> {
        let started = Instant::now();
        let result = self.surface.write_all(bytes).map_err(RenderError::from);
        self.pending_surface_write += started.elapsed();
        result
    }

    fn flush_surface(&mut self) -> Result<(), RenderError<T::Error>> {
        let started = Instant::now();
        let result = self.surface.flush().map_err(RenderError::from);
        self.pending_surface_flush += started.elapsed();
        result
    }

    fn begin_frame(&mut self) -> Result<(), RenderError<T::Error>> {
        self.write_surface(BEGIN_SYNCHRONIZED_UPDATE)?;
        Ok(())
    }

    fn end_frame(&mut self) -> Result<(), RenderError<T::Error>> {
        self.write_surface(END_SYNCHRONIZED_UPDATE)?;
        self.flush_surface()?;
        Ok(())
    }

    fn clear_dock(&mut self) -> Result<(), RenderError<T::Error>> {
        if self.dock_rows == 0 {
            return Ok(());
        }

        let mut buffer = Vec::with_capacity(32);
        append_cursor(&mut buffer, self.size.rows - self.dock_rows + 1, 1);
        buffer.extend_from_slice(b"\x1b[0J");
        self.write_surface(&buffer)?;
        Ok(())
    }

    fn draw_dock(
        &mut self,
        rows: &[String],
        cursor: Option<LiveCursor>,
    ) -> Result<(), RenderError<T::Error>> {
        if self.dock_rows == 0 {
            return Ok(());
        }

        let start = self.size.rows - self.dock_rows + 1;
        let mut buffer = Vec::new();
        append_cursor(&mut buffer, start, 1);
        buffer.extend_from_slice(b"\x1b[0J");
        append_rows(&mut buffer, rows);

        if let Some(cursor) = cursor {
            let row = cursor.row.min(self.dock_rows - 1);
            let col = cursor.col.min(self.size.cols.saturating_sub(1));
            append_cursor(&mut buffer, start + row, col + 1);
        }

        self.write_surface(&buffer)?;
        Ok(())
    }

    fn scroll_screen(&mut self, rows: u16) -> Result<(), RenderError<T::Error>> {
        if rows == 0 || self.size.rows == 0 {
            return Ok(());
        }

        let mut buffer = Vec::with_capacity(32 + rows as usize * 2);
        append_cursor(&mut buffer, self.size.rows, 1);
        append_scroll_lines(&mut buffer, rows);
        self.write_surface(&buffer)?;
        Ok(())
    }
}

fn wrap_annotated_line(line: &TranscriptLine, width: usize) -> Vec<String> {
    let mut rows = wrap_to_width(line.text(), width);
    let Some(annotation) = last_callout(line) else {
        return rows;
    };
    let Some(text) = callout_text(annotation) else {
        return rows;
    };

    let callout = format!("    [{text}]");
    let callout_width = display_width(&callout);
    if callout_width > width {
        tracing::warn!(
            line_id = ?line.id().map(LineId::get),
            terminal_width = width,
            callout_width,
            "omitting callout wider than terminal row"
        );
        return rows;
    }

    let available = width - callout_width;
    let Some(last) = rows.last_mut() else {
        return rows;
    };
    if display_width(last) > available {
        *last = clip_row_to_width(last, available);
    }
    let base_width = display_width(last);
    let padding = width.saturating_sub(base_width + callout_width);
    last.push_str(&" ".repeat(padding));
    last.push_str(&callout);
    rows
}

fn last_callout(line: &TranscriptLine) -> Option<&Annotation> {
    line.annotations().iter().rev().find(|annotation| {
        annotation
            .render
            .as_ref()
            .is_some_and(|render| render.format == "callout")
    })
}

fn callout_text(annotation: &Annotation) -> Option<&str> {
    let render = annotation.render.as_ref()?;
    render
        .text
        .as_deref()
        .filter(|text| !text.is_empty())
        .or_else(|| annotation.text.as_deref().filter(|text| !text.is_empty()))
        .or_else(|| (!annotation.kind.is_empty()).then_some(annotation.kind.as_str()))
}

fn clip_row_to_width(row: &str, max_width: usize) -> String {
    let clipped = truncate_to_width(row, max_width);
    if clipped.len() == row.len() {
        return clipped.to_owned();
    }

    let mut output = clipped.to_owned();
    let (_, had_ansi) = ansi::strip(row);
    if had_ansi {
        if !output.ends_with(ansi::RESET_STYLE) {
            output.push_str(ansi::RESET_STYLE);
        }
        if row.contains("\x1b]8;;") {
            output.push_str("\x1b]8;;\x07");
        }
    }
    output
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

fn wrap_dock(lines: &[String], width: usize) -> Vec<String> {
    lines
        .iter()
        .flat_map(|line| wrap_to_width(line, width))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use halbarad_transcript::{AnnotationRender, LineKind, TranscriptLine};

    use super::*;

    #[derive(Debug)]
    struct MockSurface {
        size: Size,
        writes: Vec<u8>,
        flushes: usize,
    }

    impl MockSurface {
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

    impl TerminalSurface for MockSurface {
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
        renderer: Renderer<MockSurface>,
        transcript: Transcript,
        last_live: Vec<String>,
        last_cursor: Option<LiveCursor>,
    }

    impl TestRenderer {
        fn new(surface: MockSurface) -> Result<Self, RenderError<Infallible>> {
            Ok(Self {
                renderer: Renderer::new(surface, DEFAULT_RESIZE_REPLAY_LINES)?,
                transcript: Transcript::default(),
                last_live: Vec::new(),
                last_cursor: None,
            })
        }

        fn with_transcript_limits(surface: MockSurface, max_lines: usize) -> Self {
            Self {
                renderer: Renderer::new(surface, DEFAULT_RESIZE_REPLAY_LINES).unwrap(),
                transcript: Transcript::new(max_lines).unwrap(),
                last_live: Vec::new(),
                last_cursor: None,
            }
        }

        fn with_limits(surface: MockSurface, max_lines: usize, resize_replay_lines: usize) -> Self {
            Self {
                renderer: Renderer::new(surface, resize_replay_lines).unwrap(),
                transcript: Transcript::new(max_lines).unwrap(),
                last_live: Vec::new(),
                last_cursor: None,
            }
        }

        fn transcript(&self) -> &Transcript {
            &self.transcript
        }

        fn set_limits(&mut self, max_lines: usize, replay_lines: usize) {
            self.transcript.set_limits(max_lines).unwrap();
            self.renderer.set_replay_lines(replay_lines);
        }

        fn push_history(&mut self, lines: Vec<String>) -> Result<(), RenderError<Infallible>> {
            let lines = lines
                .into_iter()
                .map(|text| TranscriptLine::new(text, LineKind::ServerOutput))
                .collect::<Vec<_>>();
            self.push_history_lines(lines)
        }

        fn push_history_lines(
            &mut self,
            lines: Vec<TranscriptLine>,
        ) -> Result<(), RenderError<Infallible>> {
            self.transcript.commit(lines).unwrap();
            let live = self.last_live.clone();
            let cursor = self.last_cursor;
            self.renderer.render(&self.transcript, live, cursor)
        }

        fn push_history_with_live(
            &mut self,
            lines: Vec<String>,
            live: Vec<String>,
            cursor: Option<LiveCursor>,
        ) -> Result<(), RenderError<Infallible>> {
            let lines = lines
                .into_iter()
                .map(|text| TranscriptLine::new(text, LineKind::ServerOutput))
                .collect::<Vec<_>>();
            self.transcript.commit(lines).unwrap();
            self.renderer
                .render(&self.transcript, live.clone(), cursor)?;
            self.last_live = live;
            self.last_cursor = cursor;
            Ok(())
        }

        fn render_live(&mut self, lines: Vec<String>) -> Result<(), RenderError<Infallible>> {
            self.renderer
                .render(&self.transcript, lines.clone(), None)?;
            self.last_live = lines;
            self.last_cursor = None;
            Ok(())
        }

        fn render_live_with_cursor(
            &mut self,
            lines: Vec<String>,
            cursor: LiveCursor,
        ) -> Result<(), RenderError<Infallible>> {
            self.renderer
                .render(&self.transcript, lines.clone(), Some(cursor))?;
            self.last_live = lines;
            self.last_cursor = Some(cursor);
            Ok(())
        }
    }

    impl std::ops::Deref for TestRenderer {
        type Target = Renderer<MockSurface>;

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
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        assert_eq!(renderer.surface.take(), "\x1b[r\x1b[2J\x1b[H");

        renderer.push_history(vec!["one".to_owned()]).unwrap();
        assert_eq!(renderer.surface.take(), frame("\x1b[1;1Hone"));

        renderer.render_live(vec!["dock".to_owned()]).unwrap();
        assert_eq!(renderer.surface.take(), frame("\x1b[10;1H\x1b[0Jdock"));

        renderer.push_history(vec!["two".to_owned()]).unwrap();
        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[10;1H\x1b[0J\x1b[2;1Htwo\x1b[10;1H\x1b[0Jdock")
        );
    }

    #[test]
    fn sets_a_sanitized_window_title() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.surface.take();

        renderer.set_title("Halbarad \u{2694}\x07\x1b").unwrap();
        assert_eq!(renderer.surface.take(), "\x1b]0;Halbarad \u{2694}\x07");
    }

    #[test]
    fn writes_and_flushes_osc_sequences() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.surface.take();
        renderer.surface.flushes = 0;

        renderer.write_osc("\x1b]9;hello\x1b\\").unwrap();
        assert_eq!(renderer.surface.take(), "\x1b]9;hello\x1b\\");
        assert_eq!(renderer.surface.flushes, 1);
    }

    #[test]
    fn wraps_history_rows_before_counting_them() {
        let mut renderer = TestRenderer::new(MockSurface::new(5, 8)).unwrap();
        renderer.surface.take();

        renderer.push_history(vec!["abcdef".to_owned()]).unwrap();
        assert_eq!(renderer.surface.take(), frame("\x1b[1;1Habcde\r\nf"));
    }

    #[test]
    fn growing_dock_scrolls_history_before_drawing_dock() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.surface.take();

        let history = (0..8).map(|index| format!("h{index}")).collect::<Vec<_>>();
        renderer.push_history(history).unwrap();
        renderer.surface.take();

        renderer.render_live(vec!["one".to_owned()]).unwrap();
        renderer.surface.take();

        renderer
            .render_live(vec!["one".to_owned(), "two".to_owned(), "three".to_owned()])
            .unwrap();
        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[10;1H\x1b[0J\x1b[10;1H\r\n\x1b[8;1H\x1b[0Jone\r\ntwo\r\nthree")
        );
    }

    #[test]
    fn places_cursor_inside_the_dock() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.surface.take();

        renderer
            .render_live_with_cursor(
                vec!["alpha".to_owned(), "beta".to_owned()],
                LiveCursor { row: 0, col: 1 },
            )
            .unwrap();
        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[9;1H\x1b[0Jalpha\r\nbeta\x1b[9;2H")
        );
    }

    #[test]
    fn preserves_sgr_across_wrapped_history() {
        let mut renderer = TestRenderer::new(MockSurface::new(5, 8)).unwrap();
        renderer.surface.take();

        renderer
            .push_history(vec!["\x1b[31mabcdef\x1b[0m".to_owned()])
            .unwrap();
        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[1;1H\x1b[31mabcde\r\nf\x1b[0m")
        );
    }

    #[test]
    fn preserves_osc8_hyperlinks_in_history() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 8)).unwrap();
        renderer.surface.take();

        let link = "\x1b]8;;https://example.com\x07link\x1b]8;;\x07";
        renderer.push_history(vec![link.to_owned()]).unwrap();
        assert_eq!(renderer.surface.take(), frame(&format!("\x1b[1;1H{link}")));
    }

    #[test]
    fn refresh_size_defers_output_until_replay() {
        let mut renderer = TestRenderer::new(MockSurface::new(10, 6)).unwrap();
        renderer.surface.take();

        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();
        renderer.surface.take();

        assert!(!renderer.resize_pending);
        renderer.surface.size = Size { cols: 20, rows: 10 };
        renderer.refresh_size().unwrap();
        assert!(renderer.resize_pending);

        assert_eq!(renderer.size(), Size { cols: 20, rows: 10 });
        assert_eq!(renderer.surface.take(), "");

        renderer.render_live(vec!["dock".to_owned()]).unwrap();
        assert!(!renderer.resize_pending);
        assert_eq!(renderer.history_end, 1);
        assert_eq!(renderer.dock_rows, 1);
        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1Hone\x1b[10;1H\x1b[0Jdock")
        );
    }

    #[test]
    fn replay_rewraps_styled_transcript_and_preserves_logical_lines() {
        let mut renderer = TestRenderer::new(MockSurface::new(10, 6)).unwrap();
        renderer.surface.take();

        let styled = "\x1b[31mabcdef\x1b[0m";
        renderer.push_history(vec![styled.to_owned()]).unwrap();
        renderer.render_live(vec!["x".to_owned()]).unwrap();
        renderer.surface.take();
        let before_replay = renderer.transcript().lines().cloned().collect::<Vec<_>>();

        renderer.surface.size = Size { cols: 5, rows: 6 };
        renderer.refresh_size().unwrap();
        renderer.render_live(vec!["x".to_owned()]).unwrap();

        assert_eq!(
            renderer.surface.take(),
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
        assert_eq!(
            renderer.transcript().lines().cloned().collect::<Vec<_>>(),
            before_replay
        );
        assert_eq!(renderer.history_end, 2);
        assert_eq!(renderer.dock_rows, 1);
    }

    #[test]
    fn replay_on_height_only_resize_rebuilds_layout() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.surface.take();

        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();
        renderer.surface.take();

        renderer.surface.size = Size { cols: 20, rows: 6 };
        renderer.refresh_size().unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();

        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1Hone\x1b[6;1H\x1b[0Jdock")
        );
        assert_eq!(renderer.history_end, 1);
        assert_eq!(renderer.dock_rows, 1);
    }

    #[test]
    fn replay_preserves_osc8_hyperlinks() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 6)).unwrap();
        renderer.surface.take();

        let link = "\x1b]8;;https://example.com\x07link\x1b]8;;\x07";
        renderer.push_history(vec![link.to_owned()]).unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();
        renderer.surface.take();

        renderer.surface.size = Size { cols: 20, rows: 10 };
        renderer.refresh_size().unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();

        assert_eq!(
            renderer.surface.take(),
            frame(&format!(
                "\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1H{link}\x1b[10;1H\x1b[0Jdock"
            ))
        );
    }

    #[test]
    fn replay_retains_history_that_scrolled_into_native_scrollback() {
        let mut renderer = TestRenderer::new(MockSurface::new(10, 4)).unwrap();
        renderer.surface.take();

        let history = (0..10).map(|index| format!("h{index}")).collect::<Vec<_>>();
        renderer.push_history(history).unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();
        renderer.surface.take();
        assert_eq!(renderer.transcript().len(), 10);

        renderer.surface.size = Size { cols: 20, rows: 8 };
        renderer.refresh_size().unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();

        let output = renderer.surface.take();
        assert!(output.contains("\x1b[r\x1b[2J\x1b[H\x1b[3J"));
        for index in 0..10 {
            assert_eq!(output.matches(&format!("h{index}")).count(), 1);
        }
        assert_eq!(renderer.history_end, 7);
        assert_eq!(renderer.transcript().len(), 10);
    }

    #[test]
    fn replay_places_cursor_inside_new_dock() {
        let mut renderer = TestRenderer::new(MockSurface::new(10, 6)).unwrap();
        renderer.surface.take();

        renderer
            .render_live_with_cursor(vec!["compose".to_owned()], LiveCursor { row: 0, col: 3 })
            .unwrap();
        renderer.surface.take();

        renderer.surface.size = Size { cols: 20, rows: 10 };
        renderer.refresh_size().unwrap();
        renderer
            .render_live_with_cursor(vec!["compose".to_owned()], LiveCursor { row: 0, col: 3 })
            .unwrap();

        assert_eq!(renderer.history_end, 0);
        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[10;1H\x1b[0Jcompose\x1b[10;4H")
        );
    }

    #[test]
    fn pending_resize_rejects_a_dock_that_no_longer_fits() {
        let mut renderer = TestRenderer::new(MockSurface::new(10, 4)).unwrap();
        renderer.surface.take();
        renderer
            .render_live(vec!["one".to_owned(), "two".to_owned()])
            .unwrap();

        renderer.surface.size = Size { cols: 10, rows: 2 };
        renderer.refresh_size().unwrap();
        assert!(matches!(
            renderer.render_live(vec!["one".to_owned(), "two".to_owned()]),
            Err(RenderError::DockTooTall {
                rows: 2,
                terminal_rows: 2
            })
        ));
    }

    #[test]
    fn push_history_while_resize_pending_replays_existing_dock() {
        let mut renderer = TestRenderer::new(MockSurface::new(10, 6)).unwrap();
        renderer.surface.take();

        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer
            .render_live_with_cursor(vec!["dock".to_owned()], LiveCursor { row: 0, col: 2 })
            .unwrap();
        renderer.surface.take();

        renderer.surface.size = Size { cols: 20, rows: 10 };
        renderer.refresh_size().unwrap();
        renderer.push_history(vec!["two".to_owned()]).unwrap();

        assert_eq!(renderer.history_end, 2);
        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1Hone\r\ntwo\x1b[10;1H\x1b[0Jdock\x1b[10;3H")
        );
    }

    #[test]
    fn resize_replay_window_counts_logical_lines_before_wrapping() {
        let mut renderer = TestRenderer::with_limits(MockSurface::new(10, 8), 10, 2);
        renderer.surface.take();
        renderer
            .push_history(vec![
                "old".to_owned(),
                "abcdefgh".to_owned(),
                "tail".to_owned(),
            ])
            .unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();
        renderer.surface.take();

        renderer.surface.size = Size { cols: 4, rows: 8 };
        renderer.refresh_size().unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();

        assert_eq!(
            renderer.surface.take(),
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
        let mut renderer = TestRenderer::with_limits(MockSurface::new(10, 6), 10, 3);
        renderer.surface.take();
        renderer
            .push_history(
                ["one", "two", "three", "four"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            )
            .unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();
        renderer.surface.take();

        renderer.set_limits(2, 1);
        assert_eq!(renderer.resize_replay_lines(), 1);
        assert_eq!(
            renderer
                .transcript()
                .lines()
                .map(TranscriptLine::text)
                .collect::<Vec<_>>(),
            vec!["three", "four"]
        );

        renderer.surface.size = Size { cols: 20, rows: 8 };
        renderer.refresh_size().unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();

        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1Hfour\x1b[8;1H\x1b[0Jdock")
        );
        assert_eq!(renderer.history_end, 1);
        assert_eq!(renderer.transcript().len(), 2);
    }

    #[test]
    fn zero_replay_window_redraws_only_the_dock_on_resize() {
        let mut renderer = TestRenderer::with_limits(MockSurface::new(10, 6), 10, 0);
        renderer.surface.take();
        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();
        renderer.surface.take();

        renderer.surface.size = Size { cols: 20, rows: 8 };
        renderer.refresh_size().unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();

        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[8;1H\x1b[0Jdock")
        );
        assert_eq!(renderer.history_end, 0);
        assert_eq!(renderer.transcript().len(), 1);
    }

    #[test]
    fn normal_output_never_clears_scrollback_without_a_resize() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 6)).unwrap();
        let startup = renderer.surface.take();
        assert_eq!(startup, "\x1b[r\x1b[2J\x1b[H");
        assert!(!startup.contains("\x1b[3J"));

        renderer
            .push_history(vec!["one".to_owned(), "two".to_owned()])
            .unwrap();
        renderer
            .render_live_with_cursor(vec!["dock".to_owned()], LiveCursor { row: 0, col: 2 })
            .unwrap();
        renderer
            .push_history_with_live(vec!["three".to_owned()], vec!["dock2".to_owned()], None)
            .unwrap();
        renderer.render_live(vec!["compose".to_owned()]).unwrap();

        let output = renderer.surface.take();
        assert!(!output.contains("\x1b[3J"), "{output:?}");
        assert!(!output.contains("\x1b[2J"), "{output:?}");
        assert_eq!(renderer.transcript().len(), 3);
    }

    #[test]
    fn unchanged_resize_is_a_noop_and_preserves_scrollback() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.surface.take();
        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();
        renderer.surface.take();

        renderer.refresh_size().unwrap();
        assert_eq!(renderer.surface.take(), "");

        renderer.render_live(vec!["next".to_owned()]).unwrap();
        let output = renderer.surface.take();
        assert_eq!(output, frame("\x1b[10;1H\x1b[0J\x1b[10;1H\x1b[0Jnext"));
        assert!(!output.contains("\x1b[3J"), "{output:?}");
        assert!(!output.contains("\x1b[2J"), "{output:?}");
    }

    #[test]
    fn transcript_records_finished_lines_but_not_live_dock() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.surface.take();

        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.render_live(vec!["compose".to_owned()]).unwrap();
        renderer.push_history(vec!["two".to_owned()]).unwrap();

        assert_eq!(
            renderer
                .transcript()
                .lines()
                .map(TranscriptLine::text)
                .collect::<Vec<_>>(),
            vec!["one", "two"]
        );
        let lines = renderer.transcript().lines().cloned().collect::<Vec<_>>();
        assert_eq!(
            lines.iter().map(TranscriptLine::text).collect::<Vec<_>>(),
            ["one", "two"]
        );
        assert!(
            lines
                .iter()
                .all(|line| { line.id().is_some() && line.timestamp().is_some() })
        );
    }

    #[test]
    fn commit_larger_than_retention_renders_retained_tail() {
        let mut renderer = TestRenderer::with_transcript_limits(MockSurface::new(20, 10), 2);
        renderer.surface.take();

        renderer
            .push_history(vec!["one".to_owned(), "two".to_owned(), "three".to_owned()])
            .unwrap();

        assert_eq!(renderer.surface.take(), frame("\x1b[1;1Htwo\r\nthree"));
        assert_eq!(renderer.transcript().len(), 2);
        assert_eq!(renderer.transcript().last_id().map(LineId::get), Some(3));
    }

    #[test]
    fn live_update_catches_up_retained_lines_committed_without_render() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.surface.take();

        renderer
            .transcript
            .commit([TranscriptLine::new("missed", LineKind::ServerOutput)])
            .unwrap();
        assert_eq!(renderer.transcript.last_id().map(LineId::get), Some(1));

        renderer.render_live(vec!["dock".to_owned()]).unwrap();
        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[1;1Hmissed\x1b[10;1H\x1b[0Jdock")
        );
    }

    #[test]
    fn render_catches_up_missed_retained_lines() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.push_history(vec!["one".to_owned()]).unwrap();
        renderer.surface.take();

        renderer
            .transcript
            .commit([TranscriptLine::new("two", LineKind::ServerOutput)])
            .unwrap();
        renderer.push_history(vec!["three".to_owned()]).unwrap();

        assert_eq!(renderer.surface.take(), frame("\x1b[2;1Htwo\r\nthree"));
    }

    #[test]
    fn rejects_dock_that_fills_the_screen() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 2)).unwrap();
        let error = renderer
            .render_live(vec!["one".to_owned(), "two".to_owned()])
            .unwrap_err();
        assert!(matches!(
            error,
            RenderError::DockTooTall {
                rows: 2,
                terminal_rows: 2
            }
        ));
    }

    #[test]
    fn shrinking_dock_appends_blank_without_scrolling_history() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        let history = (0..8).map(|index| format!("h{index}")).collect::<Vec<_>>();
        renderer.push_history(history).unwrap();
        renderer
            .render_live(vec![String::new(), "rule".to_owned()])
            .unwrap();
        renderer.surface.take();

        renderer
            .push_history_with_live(vec![String::new()], vec!["rule".to_owned()], None)
            .unwrap();

        assert_eq!(renderer.history_end, 9);
        assert_eq!(renderer.dock_rows, 1);
        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[9;1H\x1b[0J\x1b[9;1H\x1b[10;1H\x1b[0Jrule")
        );
    }

    fn callout_annotation(annotation_text: Option<&str>, render_text: Option<&str>) -> Annotation {
        Annotation {
            kind: "test.callout".to_owned(),
            text: annotation_text.map(str::to_owned),
            value: None,
            render: Some(AnnotationRender {
                format: "callout".to_owned(),
                text: render_text.map(str::to_owned),
                value: None,
            }),
        }
    }

    #[test]
    fn right_aligns_callout_on_an_unwrapped_line() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.surface.take();

        renderer
            .push_history_lines(vec![
                TranscriptLine::new("hello", LineKind::ServerOutput)
                    .with_annotation(callout_annotation(None, Some("bashed"))),
            ])
            .unwrap();

        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[1;1Hhello       [bashed]")
        );
    }

    #[test]
    fn attaches_callout_to_the_final_wrapped_row() {
        let mut renderer = TestRenderer::new(MockSurface::new(10, 8)).unwrap();
        renderer.surface.take();

        renderer
            .push_history_lines(vec![
                TranscriptLine::new("abcdefghijkl", LineKind::ServerOutput)
                    .with_annotation(callout_annotation(None, Some("XP"))),
            ])
            .unwrap();

        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[1;1Habcdefghij\r\nkl    [XP]")
        );
    }

    #[test]
    fn callout_wins_collision_and_clips_the_final_row() {
        let mut renderer = TestRenderer::new(MockSurface::new(10, 8)).unwrap();
        renderer.surface.take();

        renderer
            .push_history_lines(vec![
                TranscriptLine::new("abcdefghijklmnopq", LineKind::ServerOutput)
                    .with_annotation(callout_annotation(None, Some("123"))),
            ])
            .unwrap();

        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[1;1Habcdefghij\r\nk    [123]")
        );
    }

    #[test]
    fn omits_callouts_without_a_recognized_render_format() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.surface.take();

        renderer
            .push_history_lines(vec![
                TranscriptLine::new("one", LineKind::ServerOutput).with_annotation(Annotation {
                    kind: "test.noop".to_owned(),
                    text: Some("ignored".to_owned()),
                    value: None,
                    render: None,
                }),
                TranscriptLine::new("two", LineKind::ServerOutput).with_annotation(Annotation {
                    kind: "test.unknown".to_owned(),
                    text: Some("ignored".to_owned()),
                    value: None,
                    render: Some(AnnotationRender {
                        format: "alert".to_owned(),
                        text: Some("also ignored".to_owned()),
                        value: None,
                    }),
                }),
            ])
            .unwrap();

        assert_eq!(renderer.surface.take(), frame("\x1b[1;1Hone\r\ntwo"));
    }

    #[test]
    fn last_callout_wins_and_uses_text_fallback_chain() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.surface.take();

        let first = callout_annotation(None, Some("first"));
        let mut second = callout_annotation(Some("second"), None);
        second.render.as_mut().unwrap().format = "callout".to_owned();

        renderer
            .push_history_lines(vec![
                TranscriptLine::new("hi", LineKind::ServerOutput)
                    .with_annotations(vec![first, second]),
            ])
            .unwrap();

        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[1;1Hhi          [second]")
        );
    }

    #[test]
    fn callout_falls_back_to_annotation_kind() {
        let mut renderer = TestRenderer::new(MockSurface::new(20, 10)).unwrap();
        renderer.surface.take();

        renderer
            .push_history_lines(vec![
                TranscriptLine::new("x", LineKind::ServerOutput).with_annotation(Annotation {
                    kind: "mume.trophy".to_owned(),
                    text: None,
                    value: None,
                    render: Some(AnnotationRender {
                        format: "callout".to_owned(),
                        text: None,
                        value: None,
                    }),
                }),
            ])
            .unwrap();

        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[1;1Hx      [mume.trophy]")
        );
    }

    #[test]
    fn omits_callouts_wider_than_the_terminal_row() {
        let mut renderer = TestRenderer::new(MockSurface::new(10, 8)).unwrap();
        renderer.surface.take();

        renderer
            .push_history_lines(vec![
                TranscriptLine::new("hi", LineKind::ServerOutput)
                    .with_annotation(callout_annotation(None, Some("12345"))),
            ])
            .unwrap();

        assert_eq!(renderer.surface.take(), frame("\x1b[1;1Hhi"));
    }

    #[test]
    fn clipping_styled_row_resets_style_before_callout() {
        let mut renderer = TestRenderer::new(MockSurface::new(10, 8)).unwrap();
        renderer.surface.take();

        renderer
            .push_history_lines(vec![
                TranscriptLine::new("\x1b[31mabcdefghijkl\x1b[0m", LineKind::ServerOutput)
                    .with_annotation(callout_annotation(None, Some("123"))),
            ])
            .unwrap();

        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[1;1H\x1b[31mabcdefghij\r\nk\x1b[0m    [123]")
        );
    }

    #[test]
    fn replay_rewraps_callout_from_retained_annotations() {
        let mut renderer = TestRenderer::new(MockSurface::new(10, 8)).unwrap();
        renderer.surface.take();

        let line = TranscriptLine::new("abcdefghijkl", LineKind::ServerOutput)
            .with_annotation(callout_annotation(None, Some("XP")));
        renderer.push_history_lines(vec![line]).unwrap();
        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[1;1Habcdefghij\r\nkl    [XP]")
        );

        renderer.surface.size = Size { cols: 20, rows: 8 };
        renderer.refresh_size().unwrap();
        renderer.render_live(vec!["dock".to_owned()]).unwrap();

        assert_eq!(
            renderer.surface.take(),
            frame("\x1b[r\x1b[2J\x1b[H\x1b[3J\x1b[1;1Habcdefghijkl    [XP]\x1b[8;1H\x1b[0Jdock")
        );
        assert_eq!(
            renderer
                .transcript
                .lines()
                .next()
                .unwrap()
                .annotations()
                .len(),
            1
        );
    }
}
