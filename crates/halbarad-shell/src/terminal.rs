use std::collections::BTreeMap;
use std::future::Future;
use std::io::{self, Write};
use std::pin::Pin;

use crossterm::event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use futures_util::StreamExt;
use halbarad_connection::TerminalSize;
use halbarad_renderer::TerminalGuard;
use halbarad_transcript::{LineKind, Transcript};
use halbarad_user_state::{ContextAware, SubmittedLine, UserContext, UserStateHandle};

use crate::{Shell, ShellError};

use super::actions::ShellAction;

use super::config::ShellConfig;
use super::keymap::KeyContext;
use super::notice::Notice;
use super::prompt_echo::PromptEchoPolicy;
use super::raw_input::character_input;
use super::state::{InputOutcome, ShellState};
use super::submit::{ShellInput, submit};

type PendingHistory = Pin<Box<dyn Future<Output = Result<Vec<String>, ()>> + Send>>;

/// Terminal UI surface: shell state, renderer, and terminal input stream.
pub struct TerminalShell {
    state: ShellState,
    inputs: EventStream,
    user_state: Option<UserStateHandle>,
    context: UserContext,
    context_initialized: bool,
    history_generation: u64,
    pending_history: Option<(u64, PendingHistory)>,
    _guard: TerminalGuard,
}

impl Shell for TerminalShell {
    type InputEvent = Event;

    fn open(
        endpoint: &str,
        config: ShellConfig,
        user_state: Option<UserStateHandle>,
        transcript: &mut Transcript,
    ) -> Result<Self, ShellError> {
        tracing::info!(endpoint = %endpoint, "shell starting");
        let guard = TerminalGuard::enter()?;
        let mut state = ShellState::new(endpoint, config)?;
        let banner = state.banner_text();
        state.push_text(&banner, LineKind::ClientBanner, transcript)?;
        Ok(Self {
            state,
            inputs: EventStream::new(),
            user_state,
            context: UserContext::Disconnected,
            context_initialized: false,
            history_generation: 0,
            pending_history: None,
            _guard: guard,
        })
    }

    fn apply_config(&mut self, config: ShellConfig) -> Result<(), ShellError> {
        self.state.apply_config(config)
    }

    fn reset_session(
        &mut self,
        endpoint: &str,
        transcript: &mut Transcript,
    ) -> Result<(), ShellError> {
        self.state.reset_session(endpoint, transcript)
    }

    async fn next_input(&mut self) -> Option<io::Result<Self::InputEvent>> {
        let Self {
            state,
            inputs,
            pending_history,
            history_generation,
            ..
        } = self;
        loop {
            let Some((generation, future)) = pending_history.as_mut() else {
                return inputs.next().await;
            };
            let generation = *generation;
            let result = tokio::select! {
                biased;
                result = future.as_mut() => Some(result),
                event = inputs.next() => return event,
            };
            *pending_history = None;
            if generation == *history_generation
                && let Some(Ok(mut entries)) = result
            {
                let local = state
                    .input
                    .model
                    .history_entries()
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                entries.extend(local);
                state.replace_history(entries);
            }
        }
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

    fn render(&mut self, transcript: &mut Transcript) -> Result<(usize, TerminalSize), ShellError> {
        self.state.flush_notices(transcript)?;
        self.state.refresh_bound_title()?;
        let dock = self.state.compose();
        let rows = dock.lines.len();
        let size = self.state.view.renderer.size();
        let content_size = TerminalSize {
            cols: size.cols,
            rows: content_rows(size.rows, rows),
        };
        self.state
            .view
            .renderer
            .present(transcript, None, dock.lines, Some(dock.cursor))?;
        Ok((rows, content_size))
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

    fn record_submitted_line(&self, submitted_line: SubmittedLine) -> Result<(), ShellError> {
        if let Some(handle) = &self.user_state {
            handle.record_submitted_line(self.context.clone(), submitted_line)?;
        }
        Ok(())
    }

    fn drain_persistence_warning(&mut self) -> Result<bool, ShellError> {
        let Some(warning) = self
            .user_state
            .as_ref()
            .and_then(UserStateHandle::take_warning)
        else {
            return Ok(false);
        };
        self.state.enqueue_notice(Notice::warning(warning));
        Ok(true)
    }

    fn finish(&mut self, transcript: &mut Transcript) -> Result<(), ShellError> {
        self.state.flush_pending_output(transcript)?;
        self.state.refresh_bound_title()?;
        self.state
            .view
            .renderer
            .present(transcript, None, Vec::new(), None)?;
        let mut out = io::stdout();
        out.write_all(b"\r\n")?;
        out.flush()?;
        Ok(())
    }
}

impl ContextAware for TerminalShell {
    fn context_changed(&mut self, context: &UserContext) {
        if self.context_initialized && self.context == *context {
            return;
        }
        self.context = context.clone();
        self.context_initialized = true;
        self.state.replace_history(Vec::new());
        self.history_generation = self.history_generation.wrapping_add(1);
        let generation = self.history_generation;
        if let Some(handle) = self.user_state.clone() {
            let context = context.clone();
            let future: PendingHistory =
                Box::pin(async move { handle.recent_raw_history(&context).await.map_err(|_| ()) });
            self.pending_history = Some((generation, future));
        } else {
            self.pending_history = None;
        }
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
