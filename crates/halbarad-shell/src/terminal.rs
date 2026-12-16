use std::collections::BTreeMap;
use std::error::Error;
use std::future::Future;
use std::io::{self, Write};
use std::pin::Pin;

use crossterm::event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use futures_util::StreamExt;
use halbarad_connection::TerminalSize;
use halbarad_renderer::TerminalGuard;
use halbarad_user_state::{ContextAware, SubmittedLine, UserContext, UserStateHandle};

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
    context: Option<UserContext>,
    history_generation: u64,
    pending_history: Option<(u64, PendingHistory)>,
    _guard: TerminalGuard,
}

impl TerminalShell {
    pub fn open(
        endpoint: &str,
        config: ShellConfig,
        preserve_screen: bool,
        user_state: Option<UserStateHandle>,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        tracing::info!(endpoint = %endpoint, "shell starting");
        let guard = TerminalGuard::enter()?;
        let mut state = ShellState::new(endpoint, config, preserve_screen)?;
        let banner = state.banner_text();
        state.push_text(&banner)?;
        Ok(Self {
            state,
            inputs: EventStream::new(),
            user_state,
            context: None,
            history_generation: 0,
            pending_history: None,
            _guard: guard,
        })
    }

    pub async fn next_input(&mut self) -> Option<io::Result<Event>> {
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
                    .history
                    .entries()
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                entries.extend(local);
                let recalled = state.input.history_recalled();
                state.input.replace_history(entries);
                state.input.restore_history_recalled(recalled);
            }
        }
    }

    pub fn apply_action(
        &mut self,
        action: ShellAction,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.state.apply(action)
    }

    pub fn set_prompt_echo(&mut self, policy: PromptEchoPolicy) {
        self.state.set_prompt_echo(policy);
    }

    pub fn render(&mut self) -> Result<(usize, TerminalSize), Box<dyn Error + Send + Sync>> {
        self.state.flush_notices()?;
        self.state.refresh_bound_title()?;
        let dock = self.state.compose();
        let rows = dock.lines.len();
        let size = self.state.display.renderer.size();
        let content_size = TerminalSize {
            cols: size.cols,
            rows: content_rows(size.rows, rows),
        };
        self.state
            .display
            .renderer
            .set_live_with_cursor(dock.lines, dock.cursor)?;
        Ok((rows, content_size))
    }

    pub fn shell_var_names(&self) -> &[String] {
        self.state.shell_var_names()
    }

    pub fn set_shell_vars(&mut self, values: BTreeMap<String, String>) -> bool {
        self.state.set_shell_vars(values)
    }

    pub fn tick_busy(&mut self) -> bool {
        self.state.tick_busy()
    }

    pub fn handle_input(
        &mut self,
        event: Event,
    ) -> Result<ShellInput, Box<dyn Error + Send + Sync>> {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                self.state.note_keypress();
                let control = key.modifiers.contains(KeyModifiers::CONTROL);

                if self.state.input.character_mode {
                    if control && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')) {
                        return Ok(ShellInput::Interrupted);
                    }
                    if key.code == KeyCode::F(1) {
                        self.state.display.help.toggle();
                    } else if self.state.display.help.is_open()
                        && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown)
                    {
                        if key.code == KeyCode::PageUp {
                            self.state.display.help.scroll_up(5);
                        } else {
                            self.state.display.help.scroll_down(5);
                        }
                    } else if let Some(bytes) = character_input(key.code, key.modifiers) {
                        return Ok(ShellInput::Bytes(bytes));
                    }
                    return Ok(ShellInput::Internal);
                }

                let context = KeyContext {
                    secret: self.state.input.secret,
                    help_open: self.state.display.help.is_open(),
                };
                if let Some(action) = self.state.input_action(key.code, key.modifiers, context) {
                    match self.state.apply_input_action(action) {
                        InputOutcome::Continue => {}
                        InputOutcome::Quit => return Ok(ShellInput::Interrupted),
                        InputOutcome::Submit => return submit(&mut self.state),
                    }
                }
            }
            Event::Paste(text) => {
                if self.state.input.character_mode {
                    return Ok(ShellInput::Bytes(text.into_bytes()));
                }
                self.state.input.completion = None;
                self.state.input.history.reset_navigation();
                self.state.input.composer.insert_paste(&text);
                self.state.refresh_completion_preview();
            }
            Event::Resize(_, _) => {
                self.state.display.renderer.resize()?;
            }
            Event::FocusGained => self.state.set_focus(true),
            Event::FocusLost => self.state.set_focus(false),
            _ => {}
        }
        Ok(ShellInput::Internal)
    }

    pub fn finish_submit(&mut self, input_submitted: bool) {
        self.state.finish_submit(input_submitted);
    }

    pub fn record_submitted_line(
        &self,
        submitted_line: SubmittedLine,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        if let Some(handle) = &self.user_state
            && let Some(context) = &self.context
        {
            handle.record_submitted_line(context.clone(), submitted_line)?;
        }
        Ok(())
    }

    pub fn drain_persistence_warning(&mut self) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let Some(warning) = self
            .user_state
            .as_ref()
            .and_then(UserStateHandle::take_warning)
        else {
            return Ok(false);
        };
        self.state
            .apply(ShellAction::Notice(Notice::warning(warning)))?;
        Ok(true)
    }

    pub fn finish(&mut self) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.state.flush_notices()?;
        self.state.refresh_bound_title()?;
        let remaining = self.state.display.stream.finish();
        if !remaining.is_empty() {
            self.state.display.renderer.push_history(&remaining)?;
        }
        self.state.display.renderer.clear_live()?;
        let mut out = io::stdout();
        out.write_all(b"\r\n")?;
        out.flush()?;
        Ok(())
    }
}

impl ContextAware for TerminalShell {
    fn context_changed(&mut self, context: Option<&UserContext>) {
        if self.context.as_ref() == context {
            return;
        }
        self.context = context.cloned();
        self.state.input.replace_history(Vec::new());
        self.history_generation = self.history_generation.wrapping_add(1);
        let generation = self.history_generation;
        if let (Some(handle), Some(context)) = (self.user_state.clone(), context) {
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
