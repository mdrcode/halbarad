use std::collections::VecDeque;
use std::convert::Infallible;
use std::error::Error;
use std::future::pending;
use std::io::{self, Write};
use std::marker::PhantomData;
use std::time::Duration;

use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use crossterm::terminal;
use halbarad_renderer::{
    Composer, ComposerView, CrosstermTerminal, HelpPane, InputHistory, LiveCursor, PinnedRenderer,
    StreamBuffer, display_width, wrap_to_width,
};
use tokio::time::{MissedTickBehavior, interval};
use zeroize::Zeroize;

use crate::component_traits::{MudConnection, MudEngine, TerminalSize, UserInterface};
use crate::events::{ConnectionEvent, EngineEvent};

const PROMPT: &str = "\x1b[36m>\x1b[0m ";
const SECRET_PROMPT: &str = "\x1b[35mpassword>\x1b[0m ";

/// Actions the shell understands from an engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellAction {
    Print(String),
    Prompt(String),
    ClearPrompt,
    Secret(bool),
    /// Hide the composer and send input one keystroke at a time.
    CharacterMode(bool),
    StreamChunk(String),
    EndStream,
    /// Send the supplied normal input line.
    SubmitInput(String),
    /// Send the shell's current secret input.
    SubmitSecret,
    Status(String),
    Quit,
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

    async fn send_bytes(&mut self, _bytes: &[u8]) -> Result<(), Self::Error> {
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
    C: MudConnection<Event = ConnectionEvent>,
    C::Error: Error + 'static,
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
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
                last_echoed_prompt: None,
                secret: false,
                character_mode: false,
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
    last_echoed_prompt: Option<String>,
    secret: bool,
    character_mode: bool,
    status: String,
}

impl ShellState {
    fn apply(&mut self, action: ShellAction) -> Result<bool, Box<dyn Error>> {
        match action {
            ShellAction::Print(text) => {
                if let Some(previous) = self.last_echoed_prompt.take()
                    && text.trim_end() == previous.trim_end()
                {
                    return Ok(true);
                }
                self.push_text(&text)?;
            }
            ShellAction::Prompt(prompt) => {
                if let Some(previous) = self.last_echoed_prompt.take() {
                    if let Some(suffix) = prompt.strip_prefix(&previous) {
                        let suffix = suffix.trim_start();
                        self.server_prompt = (!suffix.is_empty()).then(|| suffix.to_owned());
                    } else {
                        self.server_prompt = Some(prompt);
                    }
                } else {
                    self.server_prompt = Some(prompt);
                }
            }
            ShellAction::ClearPrompt => {
                self.server_prompt = None;
            }
            ShellAction::Secret(enabled) => {
                if self.secret == enabled {
                    return Ok(true);
                }
                self.secret = enabled;
                self.composer.set_sensitive(enabled);
                self.status = if enabled {
                    "password input (masked)".to_owned()
                } else {
                    "secret input ended".to_owned()
                };
            }
            ShellAction::CharacterMode(enabled) => {
                self.character_mode = enabled;
                if enabled {
                    self.secret = false;
                    self.composer.set_sensitive(false);
                    self.composer.clear();
                }
            }
            ShellAction::StreamChunk(chunk) => self.apply_stream_chunk(&chunk)?,
            ShellAction::EndStream => {
                let remaining = self.stream.finish();
                if !remaining.is_empty() {
                    self.renderer.push_history(&remaining)?;
                }
            }
            ShellAction::Status(status) => self.status = status,
            ShellAction::SubmitInput(_) | ShellAction::SubmitSecret => {}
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

    fn push_text(&mut self, text: &str) -> Result<(), Box<dyn Error>> {
        let lines = text
            .split('\n')
            .map(|line| line.trim_end_matches('\r').to_owned())
            .collect::<Vec<_>>();
        self.renderer.push_history(&lines)?;
        Ok(())
    }

    fn take_echo_prompt(&mut self) -> Option<String> {
        let prompt = self.server_prompt.take();
        self.last_echoed_prompt = prompt
            .as_ref()
            .filter(|prompt| !prompt.trim().is_empty())
            .cloned();
        prompt.filter(|prompt| !prompt.trim().is_empty())
    }

    fn compose(&mut self) -> (Vec<String>, LiveCursor) {
        let width = self.renderer.size().cols as usize;
        let prompt = if self.secret { SECRET_PROMPT } else { PROMPT };
        let view = if self.character_mode {
            ComposerView {
                lines: Vec::new(),
                cursor: LiveCursor { row: 0, col: 0 },
            }
        } else if self.secret {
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
        let (cursor_row, cursor_col) = if self.character_mode {
            if let Some(last) = prompt_rows.last() {
                (
                    stream_rows.len() + prompt_rows.len().saturating_sub(1),
                    display_width(last),
                )
            } else if let Some(last) = stream_rows.last() {
                (stream_rows.len().saturating_sub(1), display_width(last))
            } else if let Some(last) = help_rows.last() {
                (
                    stream_rows.len() + prompt_rows.len() + help_rows.len().saturating_sub(1),
                    display_width(last),
                )
            } else {
                (0, 0)
            }
        } else {
            (
                stream_rows.len() + prompt_rows.len() + help_rows.len() + view.cursor.row as usize,
                view.cursor.col as usize,
            )
        };

        let mut live = stream_rows;
        live.extend(prompt_rows);
        live.extend(help_rows);
        live.extend(view.lines);
        live.push(format!("\x1b[2m{}\x1b[0m", self.status));

        (
            live,
            LiveCursor {
                row: cursor_row as u16,
                col: cursor_col as u16,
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
    C: MudConnection<Event = ConnectionEvent>,
    C::Error: Error + 'static,
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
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
                for action in engine.apply(EngineEvent::Connection(event)) {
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
                            let shift = key.modifiers.contains(KeyModifiers::SHIFT);
                            let alt = key.modifiers.contains(KeyModifiers::ALT);

                            if state.character_mode {
                                if control
                                    && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                                {
                                    running = false;
                                    break;
                                }
                                if key.code == KeyCode::F(1) {
                                    state.help.toggle();
                                    continue;
                                }
                                if state.help.is_open() {
                                    match key.code {
                                        KeyCode::PageUp => {
                                            state.help.scroll_up(5);
                                            continue;
                                        }
                                        KeyCode::PageDown => {
                                            state.help.scroll_down(5);
                                            continue;
                                        }
                                        _ => {}
                                    }
                                }
                                if let Some(bytes) = character_input(key.code, key.modifiers) {
                                    connection.send_bytes(&bytes).await?;
                                }
                                continue;
                            }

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
                                KeyCode::Char('j' | 'J') if control => {
                                    state.composer.insert_char('\n');
                                }
                                KeyCode::Char('\n') => state.composer.insert_char('\n'),
                                KeyCode::Enter if shift || alt => {
                                    state.composer.insert_char('\n');
                                }
                                KeyCode::Char(ch) if !alt && !control => {
                                    state.composer.insert_char(ch);
                                }
                                KeyCode::Backspace => {
                                    state.composer.backspace();
                                }
                                KeyCode::Delete => {
                                    state.composer.delete();
                                }
                                KeyCode::Left if control && shift => {
                                    state.composer.move_word_left_selecting()
                                }
                                KeyCode::Left if control => state.composer.move_word_left(),
                                KeyCode::Left if shift => {
                                    state.composer.move_left_selecting();
                                }
                                KeyCode::Left => {
                                    state.composer.move_left();
                                }
                                KeyCode::Right if control && shift => {
                                    state.composer.move_word_right_selecting()
                                }
                                KeyCode::Right if control => state.composer.move_word_right(),
                                KeyCode::Right if shift => {
                                    state.composer.move_right_selecting();
                                }
                                KeyCode::Right => {
                                    state.composer.move_right();
                                }
                                KeyCode::Home if shift => state.composer.move_home_selecting(),
                                KeyCode::Home => state.composer.move_home(),
                                KeyCode::End if shift => state.composer.move_end_selecting(),
                                KeyCode::End => state.composer.move_end(),
                                KeyCode::Up if !state.secret => {
                                    if shift {
                                        state.composer.move_up_selecting();
                                    } else if !state.composer.move_up()
                                        && let Some(text) =
                                            state.history.previous_entry(state.composer.text())
                                    {
                                        state.composer.set_text(&text);
                                    }
                                }
                                KeyCode::Down if !state.secret => {
                                    if shift {
                                        state.composer.move_down_selecting();
                                    } else if !state.composer.move_down()
                                        && let Some(text) = state.history.next_entry()
                                    {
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
                                    } else if state.composer.selection_range().is_some() {
                                        state.composer.clear_selection();
                                    } else {
                                        state.composer.clear();
                                    }
                                }
                                KeyCode::Enter => {
                                    if state.secret {
                                        let mut password = state.composer.take();
                                        state.composer.set_sensitive(false);
                                        state.secret = false;

                                        if let Some(prompt) = state.take_echo_prompt() {
                                            state.push_text(&prompt)?;
                                        }
                                        let mut send_secret = false;
                                        for action in engine.apply(EngineEvent::SecretInput) {
                                            match action {
                                                ShellAction::SubmitSecret => send_secret = true,
                                                ShellAction::SubmitInput(_) => {}
                                                other => {
                                                    if !state.apply(other)? {
                                                        running = false;
                                                        break;
                                                    }
                                                }
                                            }
                                        }
                                        if running && send_secret {
                                            state.status = "password sent".to_owned();
                                            submitted = Some(password);
                                            secret_submitted = true;
                                        } else {
                                            password.zeroize();
                                        }
                                        break;
                                    }

                                    let line = state.composer.take();
                                    let prompt = state.take_echo_prompt();
                                    if line.is_empty() {
                                        if let Some(prompt) = prompt {
                                            state.push_text(&prompt)?;
                                        }
                                        submitted = Some(String::new());
                                        break;
                                    }

                                    state.history.record(&line);
                                    let echo = match prompt {
                                        Some(prompt) => combine_prompt_input(&prompt, &line),
                                        None => format!("\x1b[36m>\x1b[0m {line}"),
                                    };
                                    state.push_text(&echo)?;

                                    let mut send_input = None;
                                    for action in engine.apply(EngineEvent::Input(line)) {
                                        match action {
                                            ShellAction::SubmitInput(text) => {
                                                send_input = Some(text);
                                            }
                                            ShellAction::SubmitSecret => {}
                                            other => {
                                                if !state.apply(other)? {
                                                    running = false;
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                    if !running {
                                        break;
                                    }
                                    if let Some(line) = send_input {
                                        submitted = Some(line);
                                        break;
                                    }
                                    continue;
                                }
                                _ => {}
                            }
                        }
                        Event::Paste(text) => {
                            if state.character_mode {
                                connection.send_bytes(text.as_bytes()).await?;
                            } else {
                                state.composer.insert_paste(&text);
                            }
                            dirty = true;
                        }
                        Event::Resize(cols, rows) => {
                            connection.resize(TerminalSize { cols, rows }).await?;
                            state.renderer.resize()?;
                            dirty = true;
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

fn combine_prompt_input(prompt: &str, input: &str) -> String {
    let mut line = prompt.to_owned();
    if !line.chars().next_back().is_some_and(char::is_whitespace) {
        line.push(' ');
    }
    line.push_str(input);
    line
}

fn character_input(code: KeyCode, modifiers: KeyModifiers) -> Option<Vec<u8>> {
    let control = modifiers.contains(KeyModifiers::CONTROL);
    match code {
        KeyCode::Char(ch) if control => {
            let lower = ch.to_ascii_lowercase();
            lower
                .is_ascii_lowercase()
                .then(|| vec![(lower as u8) & 0x1f])
        }
        KeyCode::Char(ch) => {
            let mut bytes = Vec::new();
            if modifiers.contains(KeyModifiers::ALT) {
                bytes.push(0x1b);
            }
            let mut buffer = [0u8; 4];
            bytes.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
            Some(bytes)
        }
        KeyCode::Enter => Some(b"\r\n".to_vec()),
        KeyCode::Tab => Some(vec![b'\t']),
        KeyCode::Backspace => Some(vec![0x7f]),
        KeyCode::Esc => Some(vec![0x1b]),
        KeyCode::Left => Some(b"\x1b[D".to_vec()),
        KeyCode::Right => Some(b"\x1b[C".to_vec()),
        KeyCode::Up => Some(b"\x1b[A".to_vec()),
        KeyCode::Down => Some(b"\x1b[B".to_vec()),
        KeyCode::Home => Some(b"\x1b[H".to_vec()),
        KeyCode::End => Some(b"\x1b[F".to_vec()),
        KeyCode::Delete => Some(b"\x1b[3~".to_vec()),
        KeyCode::Insert => Some(b"\x1b[2~".to_vec()),
        KeyCode::PageUp => Some(b"\x1b[5~".to_vec()),
        KeyCode::PageDown => Some(b"\x1b[6~".to_vec()),
        _ => None,
    }
}

fn help_lines() -> Vec<String> {
    vec![
        "\x1b[1mKey bindings\x1b[0m".to_owned(),
        "Enter           submit; blank line; /stream [count]".to_owned(),
        "Shift/Alt-Enter newline; Ctrl-J newline".to_owned(),
        "Shift-arrows    extend selection".to_owned(),
        "Shift-Home/End  extend selection".to_owned(),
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
    fn encodes_character_mode_input() {
        assert_eq!(
            character_input(KeyCode::Char('a'), KeyModifiers::NONE),
            Some(b"a".to_vec())
        );
        assert_eq!(
            character_input(KeyCode::Char('c'), KeyModifiers::CONTROL),
            Some(vec![3])
        );
        assert_eq!(
            character_input(KeyCode::Enter, KeyModifiers::NONE),
            Some(b"\r\n".to_vec())
        );
        assert_eq!(
            character_input(KeyCode::Backspace, KeyModifiers::NONE),
            Some(vec![0x7f])
        );
        assert_eq!(
            character_input(KeyCode::Up, KeyModifiers::NONE),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            character_input(KeyCode::Char('x'), KeyModifiers::ALT),
            Some(b"\x1bx".to_vec())
        );
        assert_eq!(character_input(KeyCode::F(2), KeyModifiers::NONE), None);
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
