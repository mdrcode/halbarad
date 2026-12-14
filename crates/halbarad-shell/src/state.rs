mod display;
mod input;
mod vars;

use std::collections::BTreeMap;
use std::error::Error;

use halbarad_renderer::DockView;

use halbarad_engine::ShellAction;

use crate::notice::{Notice, NoticeQueue};
use crate::prompt_echo::PromptEchoPolicy;

use super::chrome::is_blank_line;
use super::config::ShellConfig;
use super::keymap::InputAction;
use super::notification::{NotificationOutcome, NotificationState};
use super::prompt::LivePrompt;
use super::status::format_status;
pub(super) use display::DisplayState;
pub(super) use input::{InputOutcome, InputState};
use vars::ShellVars;

pub(super) struct ShellState {
    endpoint: String,
    config: ShellConfig,
    pub(super) input: InputState,
    pub(super) display: DisplayState,
    pub(super) pending_input: Vec<String>,
    pub(super) pending_gmcp: Vec<String>,
    pending_prompt: Option<LivePrompt>,
    notification: NotificationState,
    notices: NoticeQueue,
    shell_vars: ShellVars,
}

impl ShellState {
    pub(super) fn new(
        endpoint: &str,
        config: ShellConfig,
        preserve_screen: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let shell_vars = ShellVars::new(&config);
        let mut state = Self {
            endpoint: endpoint.to_owned(),
            input: InputState::new(),
            display: DisplayState::new(endpoint, &config, preserve_screen)?,
            pending_input: Vec::new(),
            pending_gmcp: Vec::new(),
            pending_prompt: None,
            notification: NotificationState::default(),
            notices: NoticeQueue::new(),
            shell_vars,
            config,
        };
        state.refresh_title()?;
        Ok(state)
    }

    pub(super) fn apply(&mut self, action: ShellAction) -> Result<bool, Box<dyn Error>> {
        tracing::trace!(?action, "shell action");
        match action {
            ShellAction::Print(text) => self.push_text(&text)?,
            ShellAction::ServerPrompt(prompt) => self.input.prompt.receive(prompt),
            ShellAction::ServerLine(line) => {
                if !self.input.prompt.is_committed(line.generation) {
                    self.push_text(&line.text)?;
                }
            }
            ShellAction::ClearPrompt => self.input.prompt.clear(),
            ShellAction::Readiness(ready) => {
                if self.display.ready != ready {
                    self.display.ready = ready;
                    self.display.busy_frame = 0;
                    self.display.busy_ticks = 0;
                }
            }
            ShellAction::Secret(enabled) => {
                if self.input.secret == enabled {
                    return Ok(true);
                }
                self.input.secret = enabled;
                self.input.completion = None;
                self.input.history.reset_navigation();
                self.input.clear_preview_suppression();
                self.input.composer.set_sensitive(enabled);
                self.display.status = if enabled {
                    "password input (masked)".to_owned()
                } else {
                    "secret input ended".to_owned()
                };
            }
            ShellAction::CharacterMode(enabled) => {
                self.input.character_mode = enabled;
                self.input.completion = None;
                self.input.history.reset_navigation();
                self.input.clear_preview_suppression();
                if enabled {
                    self.input.secret = false;
                    self.input.composer.set_sensitive(false);
                    self.input.composer.clear();
                }
            }
            ShellAction::StreamChunk(chunk) => self.apply_stream_chunk(&chunk)?,
            ShellAction::EndStream => {
                let remaining = self.display.stream.finish();
                if !remaining.is_empty() {
                    self.push_history_lines(remaining)?;
                }
            }
            // GMCP is exposed to Lua; the shell only renders bindings.
            ShellAction::MudName(_) => {}
            ShellAction::Status(status) => self.display.status = format_status(status),
            ShellAction::Notify { title, body } => {
                match self
                    .notification
                    .prepare(self.config.notifications, title.as_deref(), &body)
                {
                    NotificationOutcome::Sequence(sequence) => {
                        if let Err(error) = self.display.renderer.write_osc(&sequence) {
                            tracing::warn!(%error, "notification write failed");
                            return Err(error.into());
                        }
                    }
                    NotificationOutcome::Skipped(reason) => {
                        tracing::debug!(?reason, "notification skipped");
                    }
                }
            }
            ShellAction::SendGmcp(message) => self.pending_gmcp.push(message),
            ShellAction::SubmitInput(text) => self.pending_input.push(text),
            ShellAction::SubmitSecret => {}
            ShellAction::Quit => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn set_prompt_echo(&mut self, policy: PromptEchoPolicy) {
        self.input.prompt_echo = policy;
        self.display.status = format!("prompt echo: {policy}");
    }

    pub(super) fn apply_input_action(&mut self, action: InputAction) -> InputOutcome {
        use InputAction::*;

        if !matches!(action, Tab | Escape) {
            self.input.completion = None;
        }
        if !matches!(
            action,
            Tab | ToggleHelp
                | HelpPageUp
                | HelpPageDown
                | HistoryPrevious
                | HistoryNext
                | MoveUp
                | MoveDown
        ) {
            self.input.history.reset_navigation();
        }

        match action {
            Quit => return InputOutcome::Quit,
            Submit => {
                self.input.clear_preview_suppression();
                return InputOutcome::Submit;
            }
            ToggleHelp => self.display.help.toggle(),
            HelpPageUp => self.display.help.scroll_up(5),
            HelpPageDown => self.display.help.scroll_down(5),
            MoveHome => self.input.composer.move_home(),
            MoveHomeSelecting => self.input.composer.move_home_selecting(),
            MoveEnd => self.input.composer.move_end(),
            MoveEndSelecting => self.input.composer.move_end_selecting(),
            MoveLeft => {
                self.input.composer.move_left();
            }
            MoveLeftSelecting => {
                self.input.composer.move_left_selecting();
            }
            MoveRight => {
                self.input.composer.move_right();
            }
            MoveRightSelecting => {
                self.input.composer.move_right_selecting();
            }
            MoveWordLeft => self.input.composer.move_word_left(),
            MoveWordLeftSelecting => self.input.composer.move_word_left_selecting(),
            MoveWordRight => self.input.composer.move_word_right(),
            MoveWordRightSelecting => self.input.composer.move_word_right_selecting(),
            MoveUp => {
                if self.input.composer.move_up() {
                    self.input.history.reset_navigation();
                } else if let Some(text) = self
                    .input
                    .history
                    .previous_entry(self.input.composer.text())
                {
                    self.input.composer.set_text(&text);
                }
            }
            MoveUpSelecting => {
                self.input.composer.move_up_selecting();
            }
            MoveDown => {
                if self.input.composer.move_down() {
                    self.input.history.reset_navigation();
                } else if let Some(text) = self.input.history.next_entry() {
                    self.input.composer.set_text(&text);
                }
            }
            MoveDownSelecting => {
                self.input.composer.move_down_selecting();
            }
            HistoryPrevious => {
                if let Some(text) = self
                    .input
                    .history
                    .previous_entry(self.input.composer.text())
                {
                    self.input.composer.set_text(&text);
                }
            }
            HistoryNext => {
                if let Some(text) = self.input.history.next_entry() {
                    self.input.composer.set_text(&text);
                }
            }
            Tab => self.input.tab(&self.config.completions),
            DeleteWordLeft => {
                self.input.composer.delete_word_left();
            }
            DeleteWordRight => {
                self.input.composer.delete_word_right();
            }
            DeleteToStart => {
                self.input.composer.delete_to_start();
            }
            DeleteToEnd => {
                self.input.composer.delete_to_end();
            }
            Undo => {
                self.input.composer.undo();
            }
            Redo => {
                self.input.composer.redo();
            }
            InsertNewline => self.input.composer.insert_char('\n'),
            InsertChar(ch) => self.input.composer.insert_char(ch),
            Backspace => {
                self.input.composer.backspace();
            }
            Delete => {
                self.input.composer.delete();
            }
            Escape => {
                if self.input.cancel_completion() {
                } else if self.input.secret {
                    self.input.secret = false;
                    self.input.composer.set_sensitive(false);
                    self.display.status = "password input cancelled".to_owned();
                } else if self.input.composer.selection_range().is_some() {
                    self.input.composer.clear_selection();
                } else {
                    self.input.composer.clear();
                }
            }
        }
        if !matches!(
            action,
            Tab | Escape | ToggleHelp | HelpPageUp | HelpPageDown
        ) {
            self.refresh_completion_preview();
        }
        InputOutcome::Continue
    }

    pub(super) fn refresh_completion_preview(&mut self) {
        self.input.refresh_preview(
            &self.config.completions,
            self.config.completion_preview_chars,
        );
    }

    pub(super) fn enqueue_notice(&mut self, notice: Notice) {
        self.notices.push(notice);
    }

    pub(super) fn flush_notices(&mut self) -> Result<(), Box<dyn Error>> {
        let lines = self.take_notice_lines();
        self.push_history_lines_raw(lines)
    }

    fn take_notice_lines(&mut self) -> Vec<String> {
        if self.notices.is_empty() {
            return Vec::new();
        }
        self.notices
            .drain()
            .into_iter()
            .flat_map(|notice| notice.styled_lines())
            .collect()
    }

    pub(super) fn queue_input(&mut self, text: String) {
        self.pending_input.push(text);
    }

    pub(super) fn has_pending_input(&self) -> bool {
        !self.pending_input.is_empty()
    }

    pub(super) fn take_input(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_input)
    }

    pub(super) fn tick_busy(&mut self) -> bool {
        self.display.tick_busy(&self.config.input.busy_leader)
    }

    pub(super) fn set_focus(&mut self, focused: bool) {
        self.notification.set_focus(focused);
    }

    pub(super) fn note_keypress(&mut self) {
        self.notification.note_keypress();
    }

    pub(super) fn apply_stream_chunk(&mut self, chunk: &str) -> Result<(), Box<dyn Error>> {
        self.display.stream.push_chunk(chunk);
        let complete = self.display.stream.take_complete();
        if !complete.is_empty() {
            self.push_history_lines(complete)?;
        }
        Ok(())
    }

    pub(super) fn push_text(&mut self, text: &str) -> Result<(), Box<dyn Error>> {
        let lines = text
            .split('\n')
            .map(|line| line.trim_end_matches('\r').to_owned())
            .collect::<Vec<_>>();
        self.push_history_lines(lines)?;
        Ok(())
    }

    fn push_history_lines(&mut self, lines: Vec<String>) -> Result<(), Box<dyn Error>> {
        let mut all_lines = self.take_notice_lines();
        all_lines.extend(lines);
        self.push_history_lines_raw(all_lines)
    }

    fn push_history_lines_raw(&mut self, lines: Vec<String>) -> Result<(), Box<dyn Error>> {
        if lines.is_empty() {
            return Ok(());
        }
        self.display.last_transcript_blank = lines.last().is_some_and(|line| is_blank_line(line));
        let dock = self.compose();
        self.display
            .renderer
            .push_history_with_live(&lines, dock.lines, Some(dock.cursor))?;
        Ok(())
    }

    pub(super) fn take_echo_prompt(&mut self) -> Option<LivePrompt> {
        self.input.prompt.take()
    }

    pub(super) fn restore_prompt(&mut self, prompt: LivePrompt) {
        self.input.prompt.restore(prompt);
    }

    pub(super) fn finish_submit(&mut self) {
        let prompt = self.pending_prompt.take();
        // Local-only input never reached the server, so its prompt is still live.
        if !self.has_pending_input()
            && let Some(prompt) = prompt
        {
            self.restore_prompt(prompt);
        }
    }

    pub(super) fn stash_prompt(&mut self, prompt: Option<LivePrompt>) {
        self.pending_prompt = prompt;
    }

    pub(super) fn echo_prompt(&mut self, prompt: &LivePrompt) -> Result<(), Box<dyn Error>> {
        if self.input.prompt_echo != PromptEchoPolicy::Off {
            self.push_text(&prompt.text)?;
        }
        Ok(())
    }

    pub(super) fn take_gmcp(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_gmcp)
    }

    pub(super) fn refresh_title(&mut self) -> Result<(), Box<dyn Error>> {
        self.display.refresh_title(
            &self.config,
            &self.endpoint,
            &self.input,
            self.shell_vars.values(),
        )
    }

    pub(super) fn refresh_bound_title(&mut self) -> Result<(), Box<dyn Error>> {
        if self.config.bindings.title.is_empty() {
            return Ok(());
        }
        self.refresh_title()
    }

    pub(super) fn compound_delimiter(&self) -> char {
        self.config.compound_delimiter
    }

    pub(super) fn transcript_leader(&self) -> String {
        self.display.transcript_leader(
            &self.endpoint,
            &self.input,
            &self.config,
            self.shell_vars.values(),
        )
    }

    pub(super) fn input_action(
        &self,
        code: crossterm::event::KeyCode,
        modifiers: crossterm::event::KeyModifiers,
        context: super::keymap::KeyContext,
    ) -> Option<InputAction> {
        self.config.keymap.input_action(code, modifiers, context)
    }

    pub(super) fn banner_text(&self) -> String {
        self.display.banner_text(
            &self.endpoint,
            &self.input,
            &self.config,
            self.shell_vars.values(),
        )
    }

    pub(super) fn shell_var_names(&self) -> &[String] {
        self.shell_vars.names()
    }

    pub(super) fn set_shell_vars(&mut self, values: BTreeMap<String, String>) -> bool {
        self.shell_vars.update(values)
    }

    pub(super) fn compose(&mut self) -> DockView {
        self.display.compose(
            &self.input,
            &self.endpoint,
            &self.config,
            self.shell_vars.values(),
        )
    }
}
