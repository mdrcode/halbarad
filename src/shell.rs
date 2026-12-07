use std::collections::VecDeque;
use std::convert::Infallible;
use std::error::Error;
use std::fmt::Write as _;
use std::future::{Future, pending};
use std::io::{self, Write};
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use crossterm::terminal;
use halbarad_renderer::{
    Composer, CrosstermTerminal, HelpPane, InputHistory, LiveCursor, PinnedRenderer, StreamBuffer,
    wrap_to_width,
};

use crate::component_traits::{MudConnection, MudEngine, TerminalSize, UserInterface};

const PROMPT: &str = "\x1b[36m>\x1b[0m ";
const MAX_BULK_LINES: usize = 100_000;

/// Actions the shell understands from an engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellAction {
    Print(String),
    StreamChunk(String),
    EndStream,
    Status(String),
    Quit,
}

/// Demo engine: turns connection events into transcript or stream actions.
#[derive(Debug, Default)]
pub struct EchoEngine;

impl MudEngine for EchoEngine {
    type Event = String;
    type Action = ShellAction;

    fn apply(&mut self, event: Self::Event) -> Vec<Self::Action> {
        if event == "stream-end" {
            vec![ShellAction::EndStream]
        } else if let Some(chunk) = event.strip_prefix("stream:") {
            vec![ShellAction::StreamChunk(chunk.to_owned())]
        } else if let Some(status) = event.strip_prefix("status:") {
            vec![ShellAction::Status(status.to_owned())]
        } else {
            vec![ShellAction::Print(event)]
        }
    }
}

/// In-memory connection used to exercise the shell before real adapters land.
#[derive(Debug, Default)]
pub struct InMemoryConnection {
    events: VecDeque<String>,
    closed: bool,
}

impl InMemoryConnection {
    pub fn new() -> Self {
        Self::default()
    }
}

impl MudConnection for InMemoryConnection {
    type Event = String;
    type Error = Infallible;

    async fn connect(&mut self, _endpoint: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn send_line(&mut self, line: &str) -> Result<(), Self::Error> {
        if line == "/stream" {
            for chunk in [
                "Hello ",
                "from ",
                "the in-memory connection.\n",
                "Partial tail stays live.",
            ] {
                self.events.push_back(format!("stream:{chunk}"));
            }
            return Ok(());
        }

        if let Some(rest) = line.strip_prefix("/stream ") {
            match rest.trim().parse::<usize>() {
                Ok(count) if count > 0 => {
                    let requested = count;
                    let count = count.min(MAX_BULK_LINES);
                    let capped = requested > count;
                    self.events.push_back(format!(
                        "status:bulk stream: {count} lines{}",
                        if capped { " (capped)" } else { "" }
                    ));

                    let mut text = String::with_capacity(count * 32);
                    for index in 0..count {
                        let _ = writeln!(text, "stream {index:05} | bulk scroll test");
                    }
                    self.events.push_back(format!("stream:{text}"));
                }
                _ => self
                    .events
                    .push_back("status:usage: /stream [count]".to_owned()),
            }
            return Ok(());
        }

        self.events.push_back(format!("echo: {line}"));
        Ok(())
    }

    async fn next_event(&mut self) -> Option<Self::Event> {
        if let Some(event) = self.events.pop_front() {
            Some(event)
        } else if self.closed {
            None
        } else {
            pending::<Option<Self::Event>>().await
        }
    }

    async fn resize(&mut self, _size: TerminalSize) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.closed = true;
        Ok(())
    }
}

/// Main-screen shell backed by the pinned renderer.
#[derive(Debug, Default)]
pub struct TerminalShell;

impl TerminalShell {
    pub fn new() -> Self {
        Self
    }
}

impl UserInterface for TerminalShell {
    type Connection = InMemoryConnection;
    type Engine = EchoEngine;
    type Error = Box<dyn Error>;

    fn run(
        &mut self,
        mut engine: Self::Engine,
        mut connection: Self::Connection,
    ) -> Result<(), Self::Error> {
        let _guard = TerminalGuard::enter()?;
        block_on(connection.connect("in-memory"))?;

        let mut state = ShellState {
            renderer: PinnedRenderer::new(CrosstermTerminal::new())?,
            composer: Composer::new(),
            history: InputHistory::new(),
            help: HelpPane::new(help_lines()),
            stream: StreamBuffer::new(),
            status: "in-memory echo ready".to_owned(),
        };
        state
            .push_text("Halbarad shell\nIn-memory connection and echo engine.\nType /stream; F1 help; Ctrl-C quits.\n")?;

        let result = run_loop(&mut state, &mut engine, &mut connection);

        let remaining = state.stream.finish();
        if !remaining.is_empty() {
            let _ = state.renderer.push_history(&remaining);
        }
        let _ = state.renderer.clear_live();
        let _ = block_on(connection.close());

        let mut out = io::stdout();
        let _ = out.write_all(b"\r\n");
        let _ = out.flush();

        result
    }
}

struct ShellState {
    renderer: PinnedRenderer<CrosstermTerminal>,
    composer: Composer,
    history: InputHistory,
    help: HelpPane,
    stream: StreamBuffer,
    status: String,
}

impl ShellState {
    fn apply(&mut self, action: ShellAction) -> Result<bool, Box<dyn Error>> {
        match action {
            ShellAction::Print(text) => self.push_text(&text)?,
            ShellAction::StreamChunk(chunk) => {
                self.stream.push_chunk(&chunk);
                let complete = self.stream.take_complete();
                if !complete.is_empty() {
                    self.renderer.push_history(&complete)?;
                }
            }
            ShellAction::EndStream => {
                let remaining = self.stream.finish();
                if !remaining.is_empty() {
                    self.renderer.push_history(&remaining)?;
                }
            }
            ShellAction::Status(status) => self.status = status,
            ShellAction::Quit => return Ok(false),
        }
        Ok(true)
    }

    fn push_text(&mut self, text: &str) -> Result<(), Box<dyn Error>> {
        let lines = text
            .split('\n')
            .map(|line| line.trim_end_matches('\r').to_owned())
            .collect::<Vec<_>>();
        self.renderer.push_history(&lines)?;
        Ok(())
    }

    fn compose(&mut self) -> (Vec<String>, LiveCursor) {
        let width = self.renderer.size().cols as usize;
        let view = self.composer.render(PROMPT, width);

        let partial = self.stream.partial();
        let stream_rows = if partial.is_empty() {
            Vec::new()
        } else {
            wrap_to_width(partial, width)
        };

        let reserved = stream_rows.len() + view.lines.len() + 1;
        let max_help = (self.renderer.size().rows as usize).saturating_sub(reserved + 1);
        let help_rows = self.help.render(width, max_help);
        let cursor_row = stream_rows.len() + help_rows.len() + view.cursor.row as usize;

        let mut live = stream_rows;
        live.extend(help_rows);
        live.extend(view.lines);
        live.push(format!("\x1b[2m{}\x1b[0m", self.status));

        (
            live,
            LiveCursor {
                row: cursor_row as u16,
                col: view.cursor.col,
            },
        )
    }
}

fn run_loop(
    state: &mut ShellState,
    engine: &mut EchoEngine,
    connection: &mut InMemoryConnection,
) -> Result<(), Box<dyn Error>> {
    let mut dirty = true;
    let mut running = true;

    while running {
        loop {
            match poll_next_event(connection) {
                Some(Some(event)) => {
                    for action in engine.apply(event) {
                        if !state.apply(action)? {
                            running = false;
                            break;
                        }
                        dirty = true;
                    }
                }
                Some(None) => {
                    running = false;
                    break;
                }
                None => break,
            }
        }

        if !running {
            break;
        }

        if dirty {
            let (live, cursor) = state.compose();
            state.renderer.set_live_with_cursor(live, cursor)?;
            dirty = false;
        }

        if !event::poll(Duration::from_millis(25))? {
            continue;
        }

        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                dirty = true;
                let control = key.modifiers.contains(KeyModifiers::CONTROL);

                match key.code {
                    KeyCode::Char('c') if control => running = false,
                    KeyCode::Char('a' | 'A') if control => state.composer.move_home(),
                    KeyCode::Char('e' | 'E') if control => state.composer.move_end(),
                    KeyCode::Char('w') if control => {
                        state.composer.delete_word_left();
                    }
                    KeyCode::Char('u') if control => {
                        state.composer.delete_to_start();
                    }
                    KeyCode::Char('k') if control => {
                        state.composer.delete_to_end();
                    }
                    KeyCode::Char('z') if control => {
                        state.composer.undo();
                    }
                    KeyCode::Char('y') if control => {
                        state.composer.redo();
                    }
                    KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::ALT) && !control => {
                        state.composer.insert_char(ch);
                    }
                    KeyCode::Backspace => {
                        state.composer.backspace();
                    }
                    KeyCode::Delete => {
                        state.composer.delete();
                    }
                    KeyCode::Left if control => state.composer.move_word_left(),
                    KeyCode::Left => {
                        state.composer.move_left();
                    }
                    KeyCode::Right if control => state.composer.move_word_right(),
                    KeyCode::Right => {
                        state.composer.move_right();
                    }
                    KeyCode::Home => state.composer.move_home(),
                    KeyCode::End => state.composer.move_end(),
                    KeyCode::Up => {
                        if let Some(text) = state.history.previous_entry(state.composer.text()) {
                            state.composer.set_text(&text);
                        }
                    }
                    KeyCode::Down => {
                        if let Some(text) = state.history.next_entry() {
                            state.composer.set_text(&text);
                        }
                    }
                    KeyCode::PageUp if state.help.is_open() => state.help.scroll_up(5),
                    KeyCode::PageDown if state.help.is_open() => state.help.scroll_down(5),
                    KeyCode::F(1) => state.help.toggle(),
                    KeyCode::Esc => state.composer.clear(),
                    KeyCode::Enter => {
                        let line = state.composer.take();
                        if line.is_empty() {
                            continue;
                        }

                        state.history.record(&line);
                        state.push_text(&format!("\x1b[36m>\x1b[0m {line}"))?;

                        if line == "/quit" {
                            running = false;
                        } else {
                            block_on(connection.send_line(&line))?;
                        }
                    }
                    _ => {}
                }
            }
            Event::Paste(text) => {
                state.composer.insert_paste(&text);
                dirty = true;
            }
            Event::Resize(_, _) => {}
            _ => {}
        }
    }

    Ok(())
}

fn help_lines() -> Vec<String> {
    vec![
        "\x1b[1mKey bindings\x1b[0m".to_owned(),
        "Enter           submit; /stream [count] for bulk output".to_owned(),
        "Left/Right      move cursor".to_owned(),
        "Ctrl-Left/Right move by word".to_owned(),
        "Home/End Ctrl-A/E line start/end".to_owned(),
        "Backspace/Delete delete before/at cursor".to_owned(),
        "Ctrl-W/U/K      delete word/start/end".to_owned(),
        "Ctrl-Z/Y        undo/redo".to_owned(),
        "Up/Down         input history".to_owned(),
        "PageUp/PageDown scroll this pane".to_owned(),
        "F1              close help".to_owned(),
        "Ctrl-C          quit".to_owned(),
        "Paste           bracketed paste".to_owned(),
        "Stream chunks settle into native scrollback.".to_owned(),
    ]
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        if let Err(error) = crossterm::execute!(io::stdout(), EnableBracketedPaste) {
            let _ = terminal::disable_raw_mode();
            return Err(error);
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = crossterm::execute!(io::stdout(), DisableBracketedPaste);
        let _ = terminal::disable_raw_mode();
    }
}

fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let waker = Waker::noop();
    let mut context = Context::from_waker(waker);

    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

fn poll_next_event(connection: &mut InMemoryConnection) -> Option<Option<String>> {
    let mut future = pin!(connection.next_event());
    let waker = Waker::noop();
    let mut context = Context::from_waker(waker);

    match future.as_mut().poll(&mut context) {
        Poll::Ready(event) => Some(event),
        Poll::Pending => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_engine_routes_events() {
        let mut engine = EchoEngine;
        assert_eq!(
            engine.apply("echo: hi".to_owned()),
            [ShellAction::Print("echo: hi".to_owned())]
        );
        assert_eq!(
            engine.apply("stream:hello".to_owned()),
            [ShellAction::StreamChunk("hello".to_owned())]
        );
        assert_eq!(
            engine.apply("stream-end".to_owned()),
            [ShellAction::EndStream]
        );
    }

    #[test]
    fn bulk_stream_generates_requested_lines() {
        let mut connection = InMemoryConnection::new();
        block_on(connection.connect("memory")).unwrap();
        block_on(connection.send_line("/stream 500")).unwrap();

        let mut lines = 0;
        let mut saw_status = false;
        while let Some(event) = poll_next_event(&mut connection) {
            match event {
                Some(event) => {
                    if let Some(text) = event.strip_prefix("stream:") {
                        lines += text.lines().count();
                    } else if event.starts_with("status:") {
                        saw_status = true;
                    }
                }
                None => break,
            }
        }

        assert_eq!(lines, 500);
        assert!(saw_status);
    }

    #[test]
    fn in_memory_connection_echoes_and_streams() {
        let mut connection = InMemoryConnection::new();
        block_on(connection.connect("memory")).unwrap();
        block_on(connection.send_line("hello")).unwrap();
        assert_eq!(
            poll_next_event(&mut connection),
            Some(Some("echo: hello".to_owned()))
        );
        assert_eq!(poll_next_event(&mut connection), None);

        block_on(connection.send_line("/stream")).unwrap();
        let mut events = Vec::new();
        while let Some(event) = poll_next_event(&mut connection) {
            match event {
                Some(event) => events.push(event),
                None => break,
            }
        }
        assert_eq!(events.len(), 4);
        assert_eq!(events[0], "stream:Hello ");
        assert_eq!(events[3], "stream:Partial tail stays live.");
    }
}
