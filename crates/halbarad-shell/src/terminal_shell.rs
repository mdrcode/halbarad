use std::collections::BTreeMap;
use std::io::{self, Write};
use std::time::Instant;

use halbarad_protocol::TerminalSize;
use halbarad_transcript::{LineKind, Transcript};
use halbarad_tui::{CrosstermSession, Event, KeyCode, KeyEventKind, KeyModifiers, TerminalSession};

use halbarad_config::{KeyContext, NotificationWhen, RuntimeConfig};
use halbarad_input::CompletionConfig;

use crate::{FrameTimings, Shell, ShellError};

use super::actions::ShellAction;
use super::prompt_echo::PromptEchoPolicy;
use super::raw_input::character_input;
use super::state::ShellState;
use super::state::input::InputOutcome;
use super::submit::{ShellInput, submit};

/// Terminal UI surface: shell state, renderer, and terminal input session.
pub struct TerminalShell<S: TerminalSession = CrosstermSession> {
    state: ShellState,
    session: S,
}

impl<S: TerminalSession> Shell for TerminalShell<S> {
    type InputEvent = Event;

    fn open(
        endpoint: &str,
        config: RuntimeConfig,
        resize_replay_lines: usize,
        notifications: NotificationWhen,
        completion: CompletionConfig,
        transcript: &mut Transcript,
    ) -> Result<Self, ShellError> {
        tracing::info!(endpoint = %endpoint, "shell starting");
        let session = S::enter()?;
        let mut state = ShellState::new(
            endpoint,
            config,
            resize_replay_lines,
            notifications,
            completion,
        )?;
        let banner = state.banner_text();
        state.push_text(&banner, LineKind::ClientBanner, transcript)?;
        Ok(Self { state, session })
    }

    fn apply_config(&mut self, config: RuntimeConfig) -> Result<(), ShellError> {
        self.state.apply_config(config)
    }

    fn reset_session(
        &mut self,
        endpoint: &str,
        transcript: &mut Transcript,
    ) -> Result<(), ShellError> {
        self.state.reset_session(endpoint, transcript)
    }

    fn clear_history(&mut self) {
        self.state.clear_history();
    }

    fn restore_history(&mut self, entries: Vec<String>) {
        self.state.restore_history(entries);
    }

    async fn next_input(&mut self) -> Option<io::Result<Self::InputEvent>> {
        self.session.next_event().await
    }

    fn apply_action(
        &mut self,
        action: ShellAction,
        transcript: &mut Transcript,
    ) -> Result<(), ShellError> {
        self.state.apply(action, transcript)
    }

    fn set_prompt_echo(&mut self, policy: PromptEchoPolicy) {
        self.state.set_prompt_echo(policy);
    }

    fn render(
        &mut self,
        transcript: &mut Transcript,
    ) -> Result<(usize, TerminalSize, FrameTimings), ShellError> {
        let started = Instant::now();
        self.state.refresh_bound_title();
        let dock = self.state.compose();
        let size = self.state.view.renderer.size();
        self.state
            .view
            .renderer
            .render(transcript, dock.lines, Some(dock.cursor))?;
        let surface = self.state.view.renderer.last_surface_timings();
        let elapsed = started.elapsed();
        let timings = FrameTimings {
            build: elapsed
                .saturating_sub(surface.write)
                .saturating_sub(surface.flush),
            write: surface.write,
            flush: surface.flush,
        };
        let rows = self.state.view.renderer.rendered_dock_rows();
        let content_size = TerminalSize {
            cols: size.cols,
            rows: content_rows(size.rows, rows),
        };
        Ok((rows, content_size, timings))
    }

    fn shell_var_names(&self) -> &[String] {
        self.state.shell_var_names()
    }

    fn set_shell_vars(&mut self, values: BTreeMap<String, String>) -> bool {
        self.state.set_shell_vars(values)
    }

    fn tick_busy(&mut self) -> bool {
        self.state.tick_busy()
    }

    fn handle_input(
        &mut self,
        event: Self::InputEvent,
        transcript: &mut Transcript,
    ) -> Result<ShellInput, ShellError> {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                self.state.note_keypress();
                let control = key.modifiers.contains(KeyModifiers::CONTROL);

                if self.state.input.character_mode {
                    if control && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')) {
                        return Ok(ShellInput::Interrupted);
                    }
                    if key.code == KeyCode::F(1) {
                        self.state.view.help.toggle();
                    } else if self.state.view.help.is_open()
                        && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown)
                    {
                        if key.code == KeyCode::PageUp {
                            self.state.view.help.scroll_up(5);
                        } else {
                            self.state.view.help.scroll_down(5);
                        }
                    } else if let Some(bytes) = character_input(key.code, key.modifiers) {
                        return Ok(ShellInput::Bytes(bytes));
                    }
                    return Ok(ShellInput::Internal);
                }

                let context = KeyContext {
                    secret: self.state.input.secret,
                    help_open: self.state.view.help.is_open(),
                };
                if let Some(action) = self.state.input_action(key.code, key.modifiers, context) {
                    match self.state.apply_input_action(action) {
                        InputOutcome::Continue => {}
                        InputOutcome::Quit => return Ok(ShellInput::Interrupted),
                        InputOutcome::Submit => return submit(&mut self.state, transcript),
                    }
                }
            }
            Event::Paste(text) => {
                if self.state.input.character_mode {
                    return Ok(ShellInput::Bytes(text.into_bytes()));
                }
                self.state.refresh_preview_after_paste(&text);
            }
            Event::Resize(_, _) => {
                self.state.view.renderer.refresh_size()?;
            }
            Event::FocusGained => self.state.set_focus(true),
            Event::FocusLost => self.state.set_focus(false),
            _ => {}
        }
        Ok(ShellInput::Internal)
    }

    fn finish_submit(&mut self, input_submitted: bool) {
        self.state.finish_submit(input_submitted);
    }

    fn finish(&mut self, transcript: &mut Transcript) -> Result<(), ShellError> {
        self.state.flush_pending_output(transcript)?;
        self.state.refresh_bound_title();
        self.state
            .view
            .renderer
            .render(transcript, Vec::new(), None)?;
        let mut out = io::stdout();
        out.write_all(b"\r\n")?;
        out.flush()?;
        Ok(())
    }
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
