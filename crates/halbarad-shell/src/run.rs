use std::error::Error;
use std::io;

use crossterm::event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use futures_util::StreamExt;
use halbarad_connection::TerminalSize;
use halbarad_engine::{EngineEvent, MudEngine, ShellAction};
use halbarad_renderer::TerminalGuard;

use super::config::ShellConfig;
use super::keymap::KeyContext;
use super::raw_input::character_input;
use super::state::{InputOutcome, ShellState};
use super::submit::{SubmitOutcome, submit};

/// Result of one terminal input event.
pub enum ShellInput {
    None,
    Submit(SubmitOutcome),
    SendBytes(Vec<u8>),
    Quit,
}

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
        connected: bool,
        notices: impl IntoIterator<Item = String>,
    ) -> Result<Self, Box<dyn Error>> {
        tracing::info!(endpoint = %endpoint, "shell starting");
        let guard = TerminalGuard::enter()?;
        let mut state = ShellState::new(endpoint, config, preserve_screen, connected)?;
        let banner = state.banner_text();
        state.push_text(&banner)?;
        for notice in notices {
            state.push_text(&notice)?;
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

    pub fn render(&mut self) -> Result<(usize, TerminalSize), Box<dyn Error>> {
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

    pub fn poll_shell_vars<E>(&mut self, engine: &E) -> bool
    where
        E: MudEngine<Event = EngineEvent, Action = ShellAction>,
    {
        self.state.poll_shell_vars(engine)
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

    pub fn handle_input<E>(
        &mut self,
        event: Event,
        engine: &mut E,
    ) -> Result<ShellInput, Box<dyn Error>>
    where
        E: MudEngine<Event = EngineEvent, Action = ShellAction>,
    {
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
                        InputOutcome::Submit => {
                            return Ok(ShellInput::Submit(submit(&mut self.state, engine)?));
                        }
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

    pub fn finish(&mut self) -> Result<(), Box<dyn Error>> {
        let _ = self.state.refresh_bound_title();
        let remaining = self.state.display.stream.finish();
        if !remaining.is_empty() {
            let _ = self.state.display.renderer.push_history(&remaining);
        }
        let _ = self.state.display.renderer.clear_live();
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
