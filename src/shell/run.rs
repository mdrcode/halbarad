use std::error::Error;
use std::io::{self, Write};
use std::marker::PhantomData;
use std::time::Duration;

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use halbarad_renderer::{TerminalGuard, character_input};
use tokio::time::{MissedTickBehavior, interval};
use zeroize::Zeroize;

use crate::component_traits::{MudConnection, MudEngine, TerminalSize, UserInterface};
use crate::events::{ConnectionEvent, EngineEvent};

use super::actions::ShellAction;
use super::state::{ShellState, echo_plan};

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

            let mut state = ShellState::new(&endpoint, help_lines())?;
            let size = state.renderer.size();
            connection
                .resize(TerminalSize {
                    cols: size.cols,
                    rows: size.rows,
                })
                .await?;
            state.push_text(&format!(
                "Halbarad shell\nConnection: {endpoint}\nType /stream [count], /prompt-echo; F1 help; Ctrl-C quits.\n"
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
                                            state.echo_prompt(&prompt)?;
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
                                        if let Some(prompt) = &prompt {
                                            state.echo_prompt(prompt)?;
                                        }
                                        submitted = Some(String::new());
                                        break;
                                    }

                                    state.history.record(&line);
                                    let (prompt_echo, input_echo) =
                                        echo_plan(state.prompt_echo, prompt.as_ref(), &line);
                                    if let Some(prompt_echo) = prompt_echo {
                                        state.push_text(&prompt_echo)?;
                                    }
                                    state.push_text(&input_echo)?;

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

fn help_lines() -> Vec<String> {
    vec![
        "\x1b[1mKey bindings\x1b[0m".to_owned(),
        "Enter           submit; blank line; /stream [count]".to_owned(),
        "/prompt-echo    inline|separate|off".to_owned(),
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
