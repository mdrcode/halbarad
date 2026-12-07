use std::collections::VecDeque;
use std::convert::Infallible;
use std::error::Error;
use std::fmt::Write as _;
use std::future::pending;
use std::io::{self, Write};
use std::marker::PhantomData;
use std::time::Duration;

use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use crossterm::terminal;
use halbarad_renderer::{
    Composer, CrosstermTerminal, HelpPane, InputHistory, LiveCursor, PinnedRenderer, StreamBuffer,
    wrap_to_width,
};
use tokio::time::{MissedTickBehavior, interval};
use zeroize::Zeroize;

use crate::component_traits::{MudConnection, MudEngine, TerminalSize, UserInterface};
use crate::events::ConnectionEvent;

const PROMPT: &str = "\x1b[36m>\x1b[0m ";
const SECRET_PROMPT: &str = "\x1b[35mpassword>\x1b[0m ";
const MAX_BULK_LINES: usize = 100_000;

/// Actions the shell understands from an engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellAction {
    Print(String),
    Prompt(String),
    ClearPrompt,
    Secret(bool),
    StreamChunk(String),
    EndStream,
    Status(String),
    Quit,
}

/// Demo engine: turns connection events into transcript or stream actions.
#[derive(Debug, Default)]
pub struct EchoEngine;

impl MudEngine for EchoEngine {
    type Event = ConnectionEvent;
    type Action = ShellAction;

    fn apply(&mut self, event: Self::Event) -> Vec<Self::Action> {
        match event {
            ConnectionEvent::Line(line) => {
                let mut actions = vec![ShellAction::ClearPrompt, ShellAction::Print(line.clone())];
                if is_secret_prompt(&line) {
                    actions.push(ShellAction::Secret(true));
                }
                actions
            }
            ConnectionEvent::Prompt(prompt) => {
                let mut actions = vec![ShellAction::Prompt(prompt.clone())];
                if is_secret_prompt(&prompt) {
                    actions.push(ShellAction::Secret(true));
                }
                actions
            }
            ConnectionEvent::Ready => {
                vec![ShellAction::Status("server ready for input".to_owned())]
            }
            ConnectionEvent::Echo { enabled, sga } => {
                let mut actions = Vec::new();
                if enabled && !sga {
                    actions.push(ShellAction::Status(
                        "server controls echo: masked input".to_owned(),
                    ));
                    actions.push(ShellAction::Secret(true));
                } else {
                    actions.push(ShellAction::Status(if enabled {
                        "server controls echo (character mode)".to_owned()
                    } else {
                        "echo returned to client".to_owned()
                    }));
                    actions.push(ShellAction::Secret(false));
                }
                actions
            }
            ConnectionEvent::Subnegotiation { option, payload } => vec![ShellAction::Status(
                format!("telnet {}: {} bytes", option.name(), payload.len()),
            )],
        }
    }
}

fn is_secret_prompt(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let trimmed = lower.trim_end();
    let mentions_secret =
        lower.contains("password") || lower.contains("passphrase") || lower.contains("passwd");
    let prompt_shaped = trimmed.ends_with(':') || trimmed.ends_with('>');
    mentions_secret && prompt_shaped && trimmed.chars().count() <= 120
}

/// In-memory connection used to exercise the shell without a server.
#[derive(Debug, Default)]
pub struct InMemoryConnection {
    events: VecDeque<ConnectionEvent>,
    closed: bool,
}

impl InMemoryConnection {
    pub fn new() -> Self {
        Self::default()
    }
}

impl MudConnection for InMemoryConnection {
    type Event = ConnectionEvent;
    type Error = Infallible;

    async fn connect(&mut self, _endpoint: &str) -> Result<(), Self::Error> {
        Ok(())
    }

    async fn send_line(&mut self, line: &str) -> Result<(), Self::Error> {
        self.events
            .push_back(ConnectionEvent::Line(format!("echo: {line}")));
        Ok(())
    }

    async fn send_secret(&mut self, _line: &str) -> Result<(), Self::Error> {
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
pub struct TerminalShell<C, E> {
    endpoint: String,
    marker: PhantomData<(C, E)>,
}

impl<C, E> TerminalShell<C, E> {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            marker: PhantomData,
        }
    }
}

impl<C, E> UserInterface for TerminalShell<C, E>
where
    C: MudConnection,
    C::Error: Error + 'static,
    E: MudEngine<Event = C::Event, Action = ShellAction>,
{
    type Connection = C;
    type Engine = E;
    type Error = Box<dyn Error>;

    fn run(
        &mut self,
        mut engine: Self::Engine,
        mut connection: Self::Connection,
    ) -> Result<(), Self::Error> {
        let _guard = TerminalGuard::enter()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let endpoint = self.endpoint.clone();

        let result = runtime.block_on(async move {
            connection.connect(&endpoint).await?;

            let mut state = ShellState {
                renderer: PinnedRenderer::new(CrosstermTerminal::new())?,
                composer: Composer::new(),
                history: InputHistory::new(),
                help: HelpPane::new(help_lines()),
                stream: StreamBuffer::new(),
                server_prompt: None,
                secret: false,
                status: format!("connected: {endpoint}"),
            };
            let size = state.renderer.size();
            connection
                .resize(TerminalSize {
                    cols: size.cols,
                    rows: size.rows,
                })
                .await?;
            state.push_text(&format!(
                "Halbarad shell\nConnection: {endpoint}\nType /stream [count]; F1 help; Ctrl-C quits.\n"
            ))?;

            let result = run_loop(&mut state, &mut engine, &mut connection).await;

            let remaining = state.stream.finish();
            if !remaining.is_empty() {
                let _ = state.renderer.push_history(&remaining);
            }
            let _ = state.renderer.clear_live();
            let _ = connection.close().await;

            result
        });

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
    server_prompt: Option<String>,
    secret: bool,
    status: String,
}

impl ShellState {
    fn apply(&mut self, action: ShellAction) -> Result<bool, Box<dyn Error>> {
        match action {
            ShellAction::Print(text) => self.push_text(&text)?,
            ShellAction::Prompt(prompt) => self.server_prompt = Some(prompt),
            ShellAction::ClearPrompt => self.server_prompt = None,
            ShellAction::Secret(enabled) => {
                self.secret = enabled;
                self.composer.set_sensitive(enabled);
                self.status = if enabled {
                    "password input (masked)".to_owned()
                } else {
                    "secret input ended".to_owned()
                };
            }
            ShellAction::StreamChunk(chunk) => self.apply_stream_chunk(&chunk)?,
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

    fn apply_stream_chunk(&mut self, chunk: &str) -> Result<(), Box<dyn Error>> {
        self.stream.push_chunk(chunk);
        let complete = self.stream.take_complete();
        if !complete.is_empty() {
            self.renderer.push_history(&complete)?;
        }
        Ok(())
    }

    fn run_stream_command(&mut self, line: &str) -> Result<bool, Box<dyn Error>> {
        if line == "/password" {
            self.secret = true;
            self.composer.set_sensitive(true);
            self.status = "password input (masked)".to_owned();
            return Ok(true);
        }

        if line == "/stream" {
            for chunk in [
                "Hello ",
                "from ",
                "the in-memory connection.\n",
                "Partial tail stays live.",
            ] {
                self.apply_stream_chunk(chunk)?;
            }
            self.status = "demo stream: partial tail live".to_owned();
            return Ok(true);
        }

        if let Some(rest) = line.strip_prefix("/stream ") {
            match rest.trim().parse::<usize>() {
                Ok(count) if count > 0 => {
                    let requested = count;
                    let count = count.min(MAX_BULK_LINES);
                    self.apply_stream_chunk(&bulk_text(count))?;
                    self.status = format!(
                        "bulk stream: {count} lines{}",
                        if requested > count { " (capped)" } else { "" }
                    );
                }
                _ => self.status = "usage: /stream [count]".to_owned(),
            }
            return Ok(true);
        }

        Ok(false)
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
        let prompt = if self.secret { SECRET_PROMPT } else { PROMPT };
        let view = if self.secret {
            self.composer.render_masked(prompt, width, '*')
        } else {
            self.composer.render(prompt, width)
        };

        let partial = self.stream.partial();
        let stream_rows = if partial.is_empty() {
            Vec::new()
        } else {
            wrap_to_width(partial, width)
        };
        let prompt_rows = self
            .server_prompt
            .as_deref()
            .map(|prompt| wrap_to_width(prompt, width))
            .unwrap_or_default();

        let reserved = stream_rows.len() + prompt_rows.len() + view.lines.len() + 1;
        let max_help = (self.renderer.size().rows as usize).saturating_sub(reserved + 1);
        let help_rows = self.help.render(width, max_help);
        let cursor_row =
            stream_rows.len() + prompt_rows.len() + help_rows.len() + view.cursor.row as usize;

        let mut live = stream_rows;
        live.extend(prompt_rows);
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

enum Wake<E> {
    Tick,
    Connection(Option<E>),
}

async fn run_loop<C, E>(
    state: &mut ShellState,
    engine: &mut E,
    connection: &mut C,
) -> Result<(), Box<dyn Error>>
where
    C: MudConnection,
    C::Error: Error + 'static,
    E: MudEngine<Event = C::Event, Action = ShellAction>,
{
    let mut dirty = true;
    let mut running = true;
    let mut ticker = interval(Duration::from_millis(25));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);

    while running {
        if dirty {
            let (live, cursor) = state.compose();
            state.renderer.set_live_with_cursor(live, cursor)?;
            dirty = false;
        }

        let wake = tokio::select! {
            biased;
            _ = ticker.tick() => Wake::Tick,
            event = connection.next_event() => Wake::Connection(event),
        };

        match wake {
            Wake::Connection(Some(event)) => {
                for action in engine.apply(event) {
                    if !state.apply(action)? {
                        running = false;
                        break;
                    }
                    dirty = true;
                }
            }
            Wake::Connection(None) => running = false,
            Wake::Tick => {
                let mut submitted = None;
                let mut secret_submitted = false;

                while event::poll(Duration::ZERO)? {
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
                                KeyCode::Char(ch)
                                    if !key.modifiers.contains(KeyModifiers::ALT) && !control =>
                                {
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
                                KeyCode::Up if !state.secret => {
                                    if let Some(text) =
                                        state.history.previous_entry(state.composer.text())
                                    {
                                        state.composer.set_text(&text);
                                    }
                                }
                                KeyCode::Down if !state.secret => {
                                    if let Some(text) = state.history.next_entry() {
                                        state.composer.set_text(&text);
                                    }
                                }
                                KeyCode::PageUp if state.help.is_open() => {
                                    state.help.scroll_up(5);
                                }
                                KeyCode::PageDown if state.help.is_open() => {
                                    state.help.scroll_down(5);
                                }
                                KeyCode::F(1) => state.help.toggle(),
                                KeyCode::Esc => {
                                    if state.secret {
                                        state.secret = false;
                                        state.composer.set_sensitive(false);
                                        state.status = "password input cancelled".to_owned();
                                    } else {
                                        state.composer.clear();
                                    }
                                }
                                KeyCode::Enter => {
                                    if state.secret {
                                        let password = state.composer.take();
                                        state.composer.set_sensitive(false);
                                        state.secret = false;
                                        state.server_prompt = None;
                                        state.status = "password sent".to_owned();
                                        submitted = Some(password);
                                        secret_submitted = true;
                                        break;
                                    }

                                    let line = state.composer.take();
                                    if line.is_empty() {
                                        submitted = Some(String::new());
                                        break;
                                    }

                                    state.history.record(&line);
                                    state.push_text(&format!("\x1b[36m>\x1b[0m {line}"))?;

                                    if line == "/quit" {
                                        running = false;
                                        break;
                                    }
                                    if state.run_stream_command(&line)? {
                                        continue;
                                    }

                                    submitted = Some(line);
                                    break;
                                }
                                _ => {}
                            }
                        }
                        Event::Paste(text) => {
                            state.composer.insert_paste(&text);
                            dirty = true;
                        }
                        Event::Resize(cols, rows) => {
                            connection.resize(TerminalSize { cols, rows }).await?;
                        }
                        _ => {}
                    }
                }

                if let Some(mut line) = submitted {
                    let result = if secret_submitted {
                        connection.send_secret(&line).await
                    } else {
                        connection.send_line(&line).await
                    };
                    line.zeroize();
                    result?;
                }
            }
        }
    }

    Ok(())
}

fn bulk_text(count: usize) -> String {
    let mut text = String::with_capacity(count * 32);
    for index in 0..count {
        let _ = writeln!(text, "stream {index:05} | bulk scroll test");
    }
    text
}

fn help_lines() -> Vec<String> {
    vec![
        "\x1b[1mKey bindings\x1b[0m".to_owned(),
        "Enter           submit; blank line; /stream [count]".to_owned(),
        "/password       masked secret input".to_owned(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_engine_routes_events() {
        let mut engine = EchoEngine;
        assert_eq!(
            engine.apply(ConnectionEvent::Line("echo: hi".to_owned())),
            [
                ShellAction::ClearPrompt,
                ShellAction::Print("echo: hi".to_owned())
            ]
        );
        assert_eq!(
            engine.apply(ConnectionEvent::Prompt("HP: 100>".to_owned())),
            [ShellAction::Prompt("HP: 100>".to_owned())]
        );
        assert_eq!(
            engine.apply(ConnectionEvent::Prompt("Password:".to_owned())),
            [
                ShellAction::Prompt("Password:".to_owned()),
                ShellAction::Secret(true)
            ]
        );
        assert_eq!(
            engine.apply(ConnectionEvent::Ready),
            [ShellAction::Status("server ready for input".to_owned())]
        );
        assert_eq!(
            engine.apply(ConnectionEvent::Echo {
                enabled: true,
                sga: false,
            }),
            [
                ShellAction::Status("server controls echo: masked input".to_owned()),
                ShellAction::Secret(true)
            ]
        );
        assert_eq!(
            engine.apply(ConnectionEvent::Echo {
                enabled: false,
                sga: false,
            }),
            [
                ShellAction::Status("echo returned to client".to_owned()),
                ShellAction::Secret(false)
            ]
        );
        assert_eq!(
            engine.apply(ConnectionEvent::Subnegotiation {
                option: halbarad_telnet::TelnetOption::Gmcp,
                payload: b"Core.Hello {}".to_vec(),
            }),
            [ShellAction::Status("telnet GMCP: 13 bytes".to_owned())]
        );
    }

    #[test]
    fn identifies_password_prompts_narrowly() {
        assert!(is_secret_prompt("Password:"));
        assert!(is_secret_prompt("Enter your passphrase: "));
        assert!(is_secret_prompt("passwd> "));
        assert!(!is_secret_prompt("Password: Login accepted"));
        assert!(!is_secret_prompt("your password has expired"));
    }

    #[test]
    fn bulk_text_generates_requested_lines() {
        let text = bulk_text(500);
        assert_eq!(text.lines().count(), 500);
        assert!(text.starts_with("stream 00000 | bulk scroll test\n"));
        assert!(text.ends_with("stream 00499 | bulk scroll test\n"));
    }

    #[tokio::test]
    async fn in_memory_connection_echoes() {
        let mut connection = InMemoryConnection::new();
        connection.connect("memory").await.unwrap();
        connection.send_line("hello").await.unwrap();
        assert_eq!(
            connection.next_event().await,
            Some(ConnectionEvent::Line("echo: hello".to_owned()))
        );
        connection.close().await.unwrap();
        assert_eq!(connection.next_event().await, None);
    }

    #[tokio::test]
    async fn in_memory_secret_send_is_silent() {
        let mut connection = InMemoryConnection::new();
        connection.connect("memory").await.unwrap();
        connection.send_secret("hunter2").await.unwrap();
        connection.close().await.unwrap();
        assert_eq!(connection.next_event().await, None);
    }
}
