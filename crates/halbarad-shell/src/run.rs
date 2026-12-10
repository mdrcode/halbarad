use std::error::Error;
use std::io::{self, Write};
use std::marker::PhantomData;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use futures_util::StreamExt;
use halbarad_renderer::TerminalGuard;
use tokio::time::{MissedTickBehavior, interval};
use zeroize::Zeroize;

use halbarad_connection::{ConnectionEvent, MudConnection, ProtocolEmitter, TerminalSize};
use halbarad_diagnostics::{Diagnostics, DiagnosticsConfig};
use halbarad_engine::{EngineEvent, MudEngine, ShellAction};

use super::config::ShellConfig;
use super::keymap::{InputAction, KeyContext, input_action};
use super::latency::LatencyProbe;
use super::raw_input::character_input;
use super::state::{InputOutcome, ShellState};
use super::submit::{SubmitOutcome, submit};

/// Main-screen shell backed by the pinned renderer.
pub struct TerminalShell<C, E> {
    endpoint: String,
    config: ShellConfig,
    diagnostics_config: Option<DiagnosticsConfig>,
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
            diagnostics_config: None,
            marker: PhantomData,
        }
    }

    pub fn with_diagnostics(mut self, config: DiagnosticsConfig) -> Self {
        self.diagnostics_config = Some(config);
        self
    }
}

impl<C, E> TerminalShell<C, E>
where
    C: MudConnection<Event = ConnectionEvent>,
    C::Error: Error + 'static,
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
{
    /// Run the interface until shutdown.
    pub fn run(&mut self, mut engine: E, mut connection: C) -> Result<(), Box<dyn Error>> {
        tracing::info!(endpoint = %self.endpoint, "shell starting");
        let _guard = TerminalGuard::enter()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let endpoint = self.endpoint.clone();
        let config = self.config.clone();
        let diagnostics_config = self.diagnostics_config.clone();

        let result = runtime.block_on(async move {
            let diagnostics = match diagnostics_config {
                Some(config) => match Diagnostics::start(config) {
                    Ok(diagnostics) => Some(diagnostics),
                    Err(error) => {
                        tracing::error!(error = %error, "diagnostics disabled");
                        None
                    }
                },
                None => None,
            };
            if let Some(diagnostics) = &diagnostics {
                let journal = diagnostics.logical_journal();
                connection
                    .set_protocol_emitter(Some(Arc::new(journal) as Arc<dyn ProtocolEmitter>));
            }

            let result = async {
                connection.connect(&endpoint).await?;

                let mut state = ShellState::new(&endpoint, config)?;
                let banner = state.banner_text();
                state.push_text(&banner)?;

                let result = run_loop(&mut state, &mut engine, &mut connection).await;
                let _ = state.reset_title();

                let remaining = state.display.stream.finish();
                if !remaining.is_empty() {
                    let _ = state.display.renderer.push_history(&remaining);
                }
                let _ = state.display.renderer.clear_live();
                let _ = connection.close().await;

                result
            }
            .await;

            if let Some(diagnostics) = diagnostics {
                diagnostics.shutdown().await;
            }

            result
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
) -> Result<(), Box<dyn Error>>
where
    C: MudConnection<Event = ConnectionEvent>,
    C::Error: Error + 'static,
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
{
    let mut probe = LatencyProbe::default();
    let mut dirty = true;
    let mut running = true;
    let mut reported_size = None;
    let started = Instant::now();
    let mut ticker = interval(Duration::from_millis(25));
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut inputs = EventStream::new();

    while running {
        if dirty {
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
                flush_gmcp(state, connection).await?;
                if !running {
                    break;
                }
                if state.tick_busy() {
                    dirty = true;
                }
            }
            Wake::Input(Some(Ok(event))) => {
                let mut submitted_lines = Vec::new();
                let mut submitted_secret = None;

                match event {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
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
                        if let Some(action) = input_action(key.code, key.modifiers, context) {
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
                                    SubmitOutcome::None => probe.cancel_submit(),
                                    SubmitOutcome::Quit => {
                                        probe.cancel_submit();
                                        running = false;
                                    }
                                    SubmitOutcome::Secret(secret) => {
                                        submitted_secret = Some(secret);
                                    }
                                    SubmitOutcome::Lines(lines) => {
                                        if lines.is_empty() {
                                            probe.cancel_submit();
                                        } else {
                                            submitted_lines.extend(lines);
                                        }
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
                    _ => {}
                }

                if !running {
                    break;
                }
                let secret_input = submitted_secret.is_some();
                let line_count = submitted_lines.len();
                let sent_any = secret_input || line_count > 0;
                if let Some(mut secret) = submitted_secret {
                    let result = connection.send_secret(&secret).await;
                    secret.zeroize();
                    result?;
                }
                for mut line in submitted_lines {
                    let result = connection.send_line(&line).await;
                    line.zeroize();
                    result?;
                }
                if sent_any {
                    probe.finish_submit(line_count, secret_input);
                }
                flush_gmcp(state, connection).await?;
            }
            Wake::Input(Some(Err(error))) => return Err(error.into()),
            Wake::Input(None) => running = false,
        }
    }

    Ok(())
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
