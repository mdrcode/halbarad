use std::error::Error;

use halbarad_input::{Completion, Composer, ComposerView, InputHistory, LiveCursor};
use halbarad_renderer::{
    CrosstermTerminal, DockChrome, DockContent, DockView, HelpPane, PinnedRenderer, RuleChrome,
    render_dock,
};

use super::stream::StreamBuffer;

use halbarad_engine::{GmcpView, PromptEchoPolicy, RoomChars, ShellAction};

use super::chrome::{
    blank_leader, completion_line, conditions_label, is_blank_line, name_label, room_chars_label,
    title_label, vitals_label,
};
use super::config::{ShellConfig, expand_template};
use super::keymap::InputAction;
use super::prompt::{LivePrompt, PromptTracker};
use super::status::format_status;

const BUSY_TICKS_PER_FRAME: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InputOutcome {
    Continue,
    Quit,
    Submit,
}

pub(super) struct InputState {
    pub(super) composer: Composer,
    pub(super) history: InputHistory,
    prompt: PromptTracker,
    pub(super) prompt_echo: PromptEchoPolicy,
    pub(super) secret: bool,
    pub(super) character_mode: bool,
    pub(super) completion: Option<Completion>,
}

pub(super) struct DisplayState {
    pub(super) renderer: PinnedRenderer<CrosstermTerminal>,
    pub(super) help: HelpPane,
    pub(super) stream: StreamBuffer,
    pub(super) status: String,
    ready: bool,
    busy_frame: usize,
    busy_ticks: u8,
    gmcp: GmcpView,
    mud_name: Option<String>,
    title: Option<String>,
    last_transcript_blank: bool,
}

pub(super) struct ShellState {
    endpoint: String,
    config: ShellConfig,
    pub(super) input: InputState,
    pub(super) display: DisplayState,
    pub(super) pending_gmcp: Vec<String>,
}

impl ShellState {
    pub(super) fn new(endpoint: &str, config: ShellConfig) -> Result<Self, Box<dyn Error>> {
        let mut state = Self {
            endpoint: endpoint.to_owned(),
            input: InputState {
                composer: Composer::new(),
                history: InputHistory::new(),
                prompt: PromptTracker::default(),
                prompt_echo: PromptEchoPolicy::default(),
                secret: false,
                character_mode: false,
                completion: None,
            },
            display: DisplayState {
                renderer: PinnedRenderer::new(CrosstermTerminal::new())?,
                help: HelpPane::new(config.help.clone()),
                stream: StreamBuffer::new(),
                status: format!("connected: {endpoint}"),
                ready: true,
                busy_frame: 0,
                busy_ticks: 0,
                gmcp: GmcpView::default(),
                mud_name: None,
                title: None,
                last_transcript_blank: false,
            },
            pending_gmcp: Vec::new(),
            config,
        };
        state.refresh_title()?;
        Ok(state)
    }

    pub(super) fn apply(&mut self, action: ShellAction) -> Result<bool, Box<dyn Error>> {
        tracing::trace!(?action, "shell action");
        match action {
            ShellAction::Print(text) => self.push_text(&text)?,
            ShellAction::Prompt(prompt) => self.input.prompt.receive(prompt),
            ShellAction::PromptLine(line) => {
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
            ShellAction::SetPromptEcho(policy) => self.input.prompt_echo = policy,
            ShellAction::Secret(enabled) => {
                if self.input.secret == enabled {
                    return Ok(true);
                }
                self.input.secret = enabled;
                self.input.completion = None;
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
            ShellAction::Gmcp(view) => {
                self.display.gmcp = view;
                self.refresh_title()?;
            }
            ShellAction::MudName(name) => {
                self.display.mud_name = Some(name);
                self.refresh_title()?;
            }
            // Parsed for a future chat surface; never write channel text to the
            // transcript implicitly.
            ShellAction::CommText(_) => {}
            ShellAction::Status(status) => self.display.status = format_status(status),
            ShellAction::SendGmcp(message) => self.pending_gmcp.push(message),
            ShellAction::SubmitInput(_) | ShellAction::SubmitSecret => {}
            ShellAction::Quit => return Ok(false),
        }
        Ok(true)
    }

    fn has_completion(&self) -> bool {
        Completion::from_sources(
            self.input.composer.text(),
            self.input.composer.cursor(),
            self.config.completions.iter().map(String::as_str),
            self.input.history.entries(),
        )
        .is_some()
    }

    fn complete(&mut self) {
        if let Some(completion) = self.input.completion.as_mut() {
            let (range, candidate) = completion.select_next();
            self.input.composer.replace_range(range, &candidate);
            return;
        }

        let Some(mut completion) = Completion::from_sources(
            self.input.composer.text(),
            self.input.composer.cursor(),
            self.config.completions.iter().map(String::as_str),
            self.input.history.entries(),
        ) else {
            return;
        };
        let (range, candidate) = completion.select_next();
        self.input.composer.replace_range(range, &candidate);
        self.input.completion = Some(completion);
    }

    pub(super) fn apply_input_action(&mut self, action: InputAction) -> InputOutcome {
        use InputAction::*;

        if !matches!(action, Tab | Escape) {
            self.input.completion = None;
        }

        match action {
            Quit => return InputOutcome::Quit,
            Submit => return InputOutcome::Submit,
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
                if !self.input.composer.move_up()
                    && let Some(text) = self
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
                if !self.input.composer.move_down()
                    && let Some(text) = self.input.history.next_entry()
                {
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
            Tab => {
                if self.input.composer.is_empty()
                    || (self.input.history.is_navigating() && !self.has_completion())
                {
                    self.input.completion = None;
                    if let Some(text) = self
                        .input
                        .history
                        .previous_entry(self.input.composer.text())
                    {
                        self.input.composer.set_text(&text);
                    }
                } else {
                    self.complete();
                }
            }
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
                if self.input.completion.take().is_some() {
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
        InputOutcome::Continue
    }

    pub(super) fn tick_busy(&mut self) -> bool {
        if self.display.ready || self.config.busy_leader.len() <= 1 {
            return false;
        }
        self.display.busy_ticks = (self.display.busy_ticks + 1) % BUSY_TICKS_PER_FRAME;
        if self.display.busy_ticks != 0 {
            return false;
        }
        self.display.busy_frame = self.display.busy_frame.wrapping_add(1);
        true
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

    pub(super) fn echo_prompt(&mut self, prompt: &LivePrompt) -> Result<(), Box<dyn Error>> {
        if self.input.prompt_echo != PromptEchoPolicy::Off {
            self.push_text(&prompt.text)?;
        }
        Ok(())
    }

    fn mode(&self) -> &'static str {
        if self.input.character_mode {
            "character"
        } else if self.input.secret {
            "secret"
        } else {
            "line"
        }
    }

    fn expand(&self, template: &str) -> String {
        expand_template(
            template,
            &[
                ("endpoint", &self.endpoint),
                ("status", &self.display.status),
                ("mode", self.mode()),
                ("prompt", self.input.prompt.text().unwrap_or("")),
            ],
        )
    }

    pub(super) fn input_leader_text(&self) -> String {
        let activity = if self.display.ready {
            None
        } else {
            self.config
                .busy_leader
                .get(self.display.busy_frame % self.config.busy_leader.len().max(1))
                .map(String::as_str)
        };
        format!(
            "{}{}",
            activity.unwrap_or(" "),
            self.expand(&self.config.input_leader)
        )
    }

    pub(super) fn take_gmcp(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_gmcp)
    }

    fn title_text(&self) -> String {
        let name = self
            .display
            .gmcp
            .char_name
            .as_ref()
            .and_then(|name| name.label());
        title_label(
            &self.config.title_template,
            &self.display.gmcp.room_chars,
            self.display.mud_name.as_deref(),
            name,
            self.display.gmcp.vitals.as_ref(),
        )
    }

    fn refresh_title(&mut self) -> Result<(), Box<dyn Error>> {
        let title = self.title_text();
        if self.display.title.as_deref() != Some(title.as_str()) {
            self.display.renderer.set_title(&title)?;
            self.display.title = Some(title);
        }
        Ok(())
    }

    pub(super) fn reset_title(&mut self) -> Result<(), Box<dyn Error>> {
        let title = title_label(
            &self.config.title_template,
            &RoomChars::default(),
            None,
            None,
            None,
        );
        if self.display.title.as_deref() != Some(title.as_str()) {
            self.display.renderer.set_title(&title)?;
            self.display.title = Some(title);
        }
        Ok(())
    }

    fn name_text(&self) -> Option<String> {
        self.display
            .gmcp
            .char_name
            .as_ref()
            .and_then(|name| name.label())
            .map(|name| name_label(&self.config.name_template, name))
            .filter(|name| !name.is_empty())
    }

    fn room_chars_text(&self) -> Option<String> {
        let text = room_chars_label(
            &self.config.room_chars_template,
            &self.display.gmcp.room_chars,
        );
        (!text.is_empty()).then_some(text)
    }

    fn conditions_text(&self) -> Option<String> {
        if self.display.gmcp.conditions.is_empty() {
            return None;
        }
        Some(conditions_label(
            &self.config.conditions_template,
            &self.display.gmcp.conditions,
        ))
    }

    fn vitals_text(&self) -> Option<String> {
        self.display
            .gmcp
            .vitals
            .as_ref()
            .filter(|vitals| !vitals.is_empty())
            .map(|vitals| vitals_label(&self.config.vitals_template, vitals))
    }

    pub(super) fn compound_delimiter(&self) -> char {
        self.config.compound_delimiter
    }

    fn status_text(&self) -> String {
        self.expand(&self.config.status)
    }

    pub(super) fn banner_text(&self) -> String {
        self.expand(&self.config.banner)
    }

    pub(super) fn compose(&mut self) -> DockView {
        let size = self.display.renderer.size();
        let width = size.cols as usize;
        let leader = if self.input.secret {
            format!(" {}", self.expand(&self.config.secret_leader))
        } else {
            self.input_leader_text()
        };
        let composer = if self.input.character_mode {
            ComposerView {
                lines: Vec::new(),
                cursor: LiveCursor { row: 0, col: 0 },
            }
        } else if self.input.secret {
            self.input.composer.render_masked(&leader, width, '*')
        } else {
            self.input.composer.render(&leader, width)
        };
        let completion = self
            .input
            .completion
            .as_ref()
            .map(completion_line)
            .map(|line| expand_template(&self.config.completion_template, &[("completion", &line)]))
            .filter(|line| !line.is_empty());
        let status = self.status_text();
        let top = &self.config.chrome.top;
        let top_center = self.expand(&top.center);
        let mut top_right = self.expand(&top.right);
        if let Some(completion) = completion.as_deref() {
            if !top_right.is_empty() {
                top_right.push(' ');
            }
            top_right.push_str(completion);
        } else if let Some(name) = self.name_text() {
            if !top_right.is_empty() {
                top_right.push(' ');
            }
            top_right.push_str(&name);
        }
        let top = RuleChrome {
            fill: top.fill.clone(),
            left: self.expand(&top.left),
            center: top_center,
            right: top_right,
            style: top.style.clone(),
        };
        let mut status_left = self.vitals_text().unwrap_or_default();
        if let Some(conditions) = self
            .conditions_text()
            .filter(|conditions| !conditions.is_empty())
        {
            if !status_left.is_empty() {
                status_left.push(' ');
            }
            status_left.push_str(&conditions);
        }
        let bottom = self.config.chrome.bottom.as_ref().map(|bottom| RuleChrome {
            fill: bottom.fill.clone(),
            left: self.expand(&bottom.left),
            center: self.expand(&bottom.center),
            right: self.expand(&bottom.right),
            style: bottom.style.clone(),
        });
        let chrome = DockChrome {
            blank_before: blank_leader(
                self.config.chrome.blank_before,
                self.display.last_transcript_blank,
            ),
            top,
            bottom,
        };
        let status2 = self.room_chars_text().unwrap_or_default();
        render_dock(
            width,
            size.rows as usize,
            DockContent {
                stream_partial: self.display.stream.partial(),
                help: &mut self.display.help,
                composer,
                order: &self.config.dock_order,
                status2: Some(&status2),
                status_left: &status_left,
                status: &status,
                character_mode: self.input.character_mode,
                chrome,
            },
        )
    }
}
