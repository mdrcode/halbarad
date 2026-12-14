use std::collections::BTreeMap;
use std::error::Error;
use std::io::{self, Write};

use crossterm::event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use futures_util::StreamExt;
use halbarad_connection::TerminalSize;
use halbarad_engine::ShellAction;
use halbarad_renderer::TerminalGuard;

use super::config::ShellConfig;
use super::keymap::KeyContext;
use super::notice::Notice;
use super::prompt_echo::PromptEchoPolicy;
use super::raw_input::character_input;
use super::state::{InputOutcome, ShellState};
use super::submit::{ShellInput, submit};

/// Terminal UI surface: shell state, renderer, and terminal input stream.
pub struct TerminalShell {
    state: ShellState,
    inputs: EventStream,
    _guard: TerminalGuard,
}

impl TerminalShell {
    pub fn open(
        endpoint: &str,
        config: ShellConfig,
        preserve_screen: bool,
        notices: impl IntoIterator<Item = Notice>,
    ) -> Result<Self, Box<dyn Error>> {
        tracing::info!(endpoint = %endpoint, "shell starting");
        let guard = TerminalGuard::enter()?;
        let mut state = ShellState::new(endpoint, config, preserve_screen)?;
        let banner = state.banner_text();
        state.push_text(&banner)?;
        for notice in notices {
            state.enqueue_notice(notice);
        }
        Ok(Self {
            state,
            inputs: EventStream::new(),
            _guard: guard,
        })
    }

    pub async fn next_input(&mut self) -> Option<io::Result<Event>> {
        self.inputs.next().await
    }

    pub fn apply_action(&mut self, action: ShellAction) -> Result<bool, Box<dyn Error>> {
        self.state.apply(action)
    }

    pub fn set_prompt_echo(&mut self, policy: PromptEchoPolicy) {
        self.state.set_prompt_echo(policy);
    }

    pub fn notice(&mut self, notice: Notice) {
        self.state.enqueue_notice(notice);
    }

    pub fn render(&mut self) -> Result<(usize, TerminalSize), Box<dyn Error>> {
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

    pub fn take_input(&mut self) -> Vec<String> {
        self.state.take_input()
    }

    pub fn take_gmcp(&mut self) -> Vec<String> {
        self.state.take_gmcp()
    }

    pub fn handle_input(&mut self, event: Event) -> Result<ShellInput, Box<dyn Error>> {
        match event {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                self.state.note_keypress();
                let control = key.modifiers.contains(KeyModifiers::CONTROL);

                if self.state.input.character_mode {
                    if control && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')) {
                        return Ok(ShellInput::Quit);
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
                        return Ok(ShellInput::SendBytes(bytes));
                    }
                    return Ok(ShellInput::None);
                }

                let context = KeyContext {
                    secret: self.state.input.secret,
                    help_open: self.state.display.help.is_open(),
                };
                if let Some(action) = self.state.input_action(key.code, key.modifiers, context) {
                    match self.state.apply_input_action(action) {
                        InputOutcome::Continue => {}
                        InputOutcome::Quit => return Ok(ShellInput::Quit),
                        InputOutcome::Submit => return submit(&mut self.state),
                    }
                }
            }
            Event::Paste(text) => {
                if self.state.input.character_mode {
                    return Ok(ShellInput::SendBytes(text.into_bytes()));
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
        Ok(ShellInput::None)
    }

    pub fn finish_submit(&mut self) {
        self.state.finish_submit();
    }

    pub fn finish(&mut self) -> Result<(), Box<dyn Error>> {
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
