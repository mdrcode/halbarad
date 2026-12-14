use std::collections::VecDeque;
use std::error::Error;
use std::io::{self, Write};
use std::marker::PhantomData;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use futures_util::StreamExt;
use halbarad_renderer::TerminalGuard;
use tokio::time::{MissedTickBehavior, interval};
use zeroize::Zeroize;

use halbarad_connection::{ConnectionEvent, MudConnection, TerminalSize};
use halbarad_engine::{EngineEvent, MudEngine, ShellAction};

use super::config::ShellConfig;
use super::keymap::{InputAction, KeyContext};
use super::latency::LatencyProbe;
use super::raw_input::character_input;
use super::state::{InputOutcome, ShellState};
use super::submit::{SubmitOutcome, submit};

/// Control returned to the app when the shell exits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellOutcome {
    Quit,
    ReloadConfig(Option<PathBuf>),
    Connect(String),
    Disconnect,
}

/// Main-screen shell backed by the pinned renderer.
pub struct TerminalShell<C, E> {
    endpoint: String,
    config: ShellConfig,
    notices: VecDeque<String>,
    preserve_screen: bool,
    connected: bool,
    started: Instant,
    marker: PhantomData<(C, E)>,
}

impl<C, E> TerminalShell<C, E> {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self::with_config(endpoint, ShellConfig::default())
    }

    pub fn with_config(endpoint: impl Into<String>, config: ShellConfig) -> Self {
        Self {
            endpoint: endpoint.into(),
            config,
            notices: VecDeque::new(),
            preserve_screen: false,
            connected: true,
            started: Instant::now(),
            marker: PhantomData,
        }
    }

    /// Queue a notice to render at the next shell start.
    pub fn enqueue_notice(&mut self, notice: impl Into<String>) {
        self.notices.push_back(notice.into());
    }

    /// Keep the current visible screen when this shell starts.
    pub fn preserve_visible_screen(&mut self) {
        self.preserve_screen = true;
    }

    /// Set whether the shell starts with a live transport.
    pub fn set_connected(&mut self, connected: bool) {
        self.connected = connected;
    }

    /// Use an engine-lifetime epoch for ticks.
    pub fn set_epoch(&mut self, started: Instant) {
        self.started = started;
    }
}

impl<C, E> TerminalShell<C, E>
where
    C: MudConnection<Event = ConnectionEvent>,
    C::Error: Error + 'static,
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
{
    /// Run the interface until shutdown on a caller-owned runtime.
    pub fn run_on(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        engine: &mut E,
        connection: &mut C,
    ) -> Result<ShellOutcome, Box<dyn Error>> {
        tracing::info!(endpoint = %self.endpoint, "shell starting");
        let _guard = TerminalGuard::enter()?;
        let endpoint = self.endpoint.clone();
        let config = self.config.clone();

        let result = runtime.block_on(async {
            let mut state =
                ShellState::new(&endpoint, config, self.preserve_screen, self.connected)?;
            let banner = state.banner_text();
            state.push_text(&banner)?;
            while let Some(notice) = self.notices.pop_front() {
                state.push_text(&notice)?;
            }

            let outcome = run_loop(&mut state, engine, connection, self.started).await;
            let _ = state.refresh_title();

            let remaining = state.display.stream.finish();
            if !remaining.is_empty() {
                let _ = state.display.renderer.push_history(&remaining);
            }
            let _ = state.display.renderer.clear_live();

            outcome
        });

        let mut out = io::stdout();
        let _ = out.write_all(b"\r\n");
        let _ = out.flush();

        result
    }
}

enum Wake<E> {
    Tick,
    Connection(Option<E>),
    Input(Option<io::Result<Event>>),
}

async fn run_loop<C, E>(
    state: &mut ShellState,
    engine: &mut E,
    connection: &mut C,
    started: Instant,
) -> Result<ShellOutcome, Box<dyn Error>>
where
    C: MudConnection<Event = ConnectionEvent>,
    C::Error: Error + 'static,
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
{
    let mut probe = LatencyProbe::default();
    let mut dirty = true;
    let mut running = true;
    let mut outcome = ShellOutcome::Quit;
    let mut reported_size = None;
    let mut ticker = interval(Duration::from_millis(25));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut inputs = EventStream::new();

    while running {
        if dirty {
            state.refresh_bound_title()?;
            probe.begin_frame();
            let dock = state.compose();
            let rows = dock.lines.len();
            let size = state.display.renderer.size();
            let content_size = TerminalSize {
                cols: size.cols,
                rows: content_rows(size.rows, rows),
            };
            if reported_size != Some(content_size) {
                connection.resize(content_size).await?;
                reported_size = Some(content_size);
            }
            state
                .display
                .renderer
                .set_live_with_cursor(dock.lines, dock.cursor)?;
            probe.finish_frame(rows);
            dirty = false;
        }

        let wake = tokio::select! {
            event = inputs.next() => Wake::Input(event),
            _ = ticker.tick() => Wake::Tick,
            event = connection.next_event() => Wake::Connection(event),
        };

        match wake {
            Wake::Connection(Some(event)) => {
                probe.begin_server_event(&event);
                for action in engine.apply(EngineEvent::Connection(event)) {
                    if !state.apply(action)? {
                        running = false;
                        break;
                    }
                    dirty = true;
                }
                if !dirty {
                    probe.cancel_server_event();
                }
                if running {
                    flush_input(state, connection).await?;
                }
                flush_gmcp(state, connection).await?;
            }
            Wake::Connection(None) => running = false,
            Wake::Tick => {
                let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                for action in engine.apply(EngineEvent::Tick(elapsed_ms)) {
                    if !state.apply(action)? {
                        running = false;
                        break;
                    }
                    dirty = true;
                }
                if running {
                    flush_input(state, connection).await?;
                }
                flush_gmcp(state, connection).await?;
                if !running {
                    break;
                }
                if state.poll_shell_vars(engine) {
                    dirty = true;
                }
                if state.tick_busy() {
                    dirty = true;
                }
            }
            Wake::Input(Some(Ok(event))) => {
                let mut submitted_secret = None;

                match event {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        state.note_keypress();
                        dirty = true;
                        let control = key.modifiers.contains(KeyModifiers::CONTROL);

                        if state.input.character_mode {
                            if control
                                && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                            {
                                running = false;
                            } else if key.code == KeyCode::F(1) {
                                state.display.help.toggle();
                            } else if state.display.help.is_open()
                                && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown)
                            {
                                if key.code == KeyCode::PageUp {
                                    state.display.help.scroll_up(5);
                                } else {
                                    state.display.help.scroll_down(5);
                                }
                            } else if let Some(bytes) = character_input(key.code, key.modifiers) {
                                connection.send_bytes(&bytes).await?;
                            }
                            continue;
                        }

                        let context = KeyContext {
                            secret: state.input.secret,
                            help_open: state.display.help.is_open(),
                        };
                        if let Some(action) = state.input_action(key.code, key.modifiers, context) {
                            if action == InputAction::Submit {
                                probe.begin_submit();
                            }
                            match state.apply_input_action(action) {
                                InputOutcome::Continue => probe.cancel_submit(),
                                InputOutcome::Quit => {
                                    probe.cancel_submit();
                                    running = false;
                                }
                                InputOutcome::Submit => match submit(state, engine)? {
                                    SubmitOutcome::None => {}
                                    SubmitOutcome::Quit => {
                                        probe.cancel_submit();
                                        running = false;
                                    }
                                    SubmitOutcome::Secret(secret) => {
                                        submitted_secret = Some(secret);
                                    }
                                    SubmitOutcome::ReloadConfig(path) => {
                                        probe.cancel_submit();
                                        outcome = ShellOutcome::ReloadConfig(path);
                                        running = false;
                                    }
                                    SubmitOutcome::Connect(endpoint) => {
                                        probe.cancel_submit();
                                        outcome = ShellOutcome::Connect(endpoint);
                                        running = false;
                                    }
                                    SubmitOutcome::Disconnect => {
                                        probe.cancel_submit();
                                        outcome = ShellOutcome::Disconnect;
                                        running = false;
                                    }
                                },
                            }
                        }
                    }
                    Event::Paste(text) => {
                        if state.input.character_mode {
                            connection.send_bytes(text.as_bytes()).await?;
                        } else {
                            state.input.completion = None;
                            state.input.history.reset_navigation();
                            state.input.composer.insert_paste(&text);
                            state.refresh_completion_preview();
                        }
                        dirty = true;
                    }
                    Event::Resize(_, _) => {
                        state.display.renderer.resize()?;
                        dirty = true;
                    }
                    Event::FocusGained => state.set_focus(true),
                    Event::FocusLost => state.set_focus(false),
                    _ => {}
                }

                if !running {
                    break;
                }
                let secret_input = submitted_secret.is_some();
                if let Some(mut secret) = submitted_secret {
                    let result = connection.send_secret(&secret).await;
                    secret.zeroize();
                    result?;
                }
                let line_count = flush_input(state, connection).await?;
                if secret_input || line_count > 0 {
                    probe.finish_submit(line_count, secret_input);
                } else {
                    probe.cancel_submit();
                }
                flush_gmcp(state, connection).await?;
            }
            Wake::Input(Some(Err(error))) => return Err(error.into()),
            Wake::Input(None) => running = false,
        }
    }

    Ok(outcome)
}

async fn flush_input<C>(state: &mut ShellState, connection: &mut C) -> Result<usize, Box<dyn Error>>
where
    C: MudConnection<Event = ConnectionEvent>,
    C::Error: Error + 'static,
{
    let lines = state.take_input();
    let count = lines.len();
    for mut line in lines {
        let result = connection.send_line(&line).await;
        line.zeroize();
        result?;
    }
    Ok(count)
}

async fn flush_gmcp<C>(state: &mut ShellState, connection: &mut C) -> Result<(), Box<dyn Error>>
where
    C: MudConnection<Event = ConnectionEvent>,
    C::Error: Error + 'static,
{
    for message in state.take_gmcp() {
        connection.send_gmcp(&message).await?;
    }
    Ok(())
}

fn content_rows(terminal_rows: u16, dock_rows: usize) -> u16 {
    terminal_rows
        .saturating_sub(u16::try_from(dock_rows).unwrap_or(u16::MAX))
        .max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_height_subtracts_dock_rows() {
        assert_eq!(content_rows(30, 5), 25);
        assert_eq!(content_rows(5, 30), 1);
        assert_eq!(content_rows(1, 0), 1);
    }
}
