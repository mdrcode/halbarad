use std::error::Error;

use halbarad_input::{Composer, ComposerView, InputHistory, LiveCursor, display_width};
use halbarad_renderer::{
    CrosstermTerminal, DockChrome, DockContent, DockView, HelpPane, PinnedRenderer, RuleChrome,
    render_dock,
};

use super::stream::StreamBuffer;

use halbarad_connection::Prompt;
use halbarad_engine::{PromptEchoPolicy, ShellAction};

use super::config::{ShellConfig, expand_template};
use super::keymap::InputAction;

const BUSY_TICKS_PER_FRAME: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InputOutcome {
    Continue,
    Quit,
    Submit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LivePrompt {
    text: String,
    generation: u64,
}

#[derive(Debug, Default)]
struct PromptTracker {
    live: Option<LivePrompt>,
    committed: Option<u64>,
}

impl PromptTracker {
    fn receive(&mut self, prompt: Prompt) {
        if self.committed == Some(prompt.generation) {
            return;
        }
        self.live = Some(LivePrompt {
            text: prompt.text,
            generation: prompt.generation,
        });
    }

    fn take(&mut self) -> Option<LivePrompt> {
        let prompt = self.live.take()?;
        self.committed = Some(prompt.generation);
        Some(prompt)
    }

    fn is_committed(&self, generation: u64) -> bool {
        self.committed == Some(generation)
    }

    fn clear(&mut self) {
        self.live = None;
    }

    fn text(&self) -> Option<&str> {
        self.live.as_ref().map(|prompt| prompt.text.as_str())
    }
}

pub(super) struct ShellState {
    endpoint: String,
    config: ShellConfig,
    pub(super) renderer: PinnedRenderer<CrosstermTerminal>,
    pub(super) composer: Composer,
    pub(super) history: InputHistory,
    pub(super) help: HelpPane,
    pub(super) stream: StreamBuffer,
    prompt: PromptTracker,
    pub(super) prompt_echo: PromptEchoPolicy,
    pub(super) secret: bool,
    pub(super) character_mode: bool,
    pub(super) status: String,
    ready: bool,
    busy_frame: usize,
    busy_ticks: u8,
    last_transcript_blank: bool,
}

impl ShellState {
    pub(super) fn new(endpoint: &str, config: ShellConfig) -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            endpoint: endpoint.to_owned(),
            help: HelpPane::new(config.help.clone()),
            config,
            renderer: PinnedRenderer::new(CrosstermTerminal::new())?,
            composer: Composer::new(),
            history: InputHistory::new(),
            stream: StreamBuffer::new(),
            prompt: PromptTracker::default(),
            prompt_echo: PromptEchoPolicy::default(),
            secret: false,
            character_mode: false,
            status: format!("connected: {endpoint}"),
            ready: true,
            busy_frame: 0,
            busy_ticks: 0,
            last_transcript_blank: false,
        })
    }

    pub(super) fn apply(&mut self, action: ShellAction) -> Result<bool, Box<dyn Error>> {
        match action {
            ShellAction::Print(text) => self.push_text(&text)?,
            ShellAction::Prompt(prompt) => self.prompt.receive(prompt),
            ShellAction::PromptLine(line) => {
                if !self.prompt.is_committed(line.generation) {
                    self.push_text(&line.text)?;
                }
            }
            ShellAction::ClearPrompt => self.prompt.clear(),
            ShellAction::Readiness(ready) => {
                if self.ready != ready {
                    self.ready = ready;
                    self.busy_frame = 0;
                    self.busy_ticks = 0;
                }
            }
            ShellAction::SetPromptEcho(policy) => self.prompt_echo = policy,
            ShellAction::Secret(enabled) => {
                if self.secret == enabled {
                    return Ok(true);
                }
                self.secret = enabled;
                self.composer.set_sensitive(enabled);
                self.status = if enabled {
                    "password input (masked)".to_owned()
                } else {
                    "secret input ended".to_owned()
                };
            }
            ShellAction::CharacterMode(enabled) => {
                self.character_mode = enabled;
                if enabled {
                    self.secret = false;
                    self.composer.set_sensitive(false);
                    self.composer.clear();
                }
            }
            ShellAction::StreamChunk(chunk) => self.apply_stream_chunk(&chunk)?,
            ShellAction::EndStream => {
                let remaining = self.stream.finish();
                if !remaining.is_empty() {
                    self.push_history_lines(remaining)?;
                }
            }
            ShellAction::Status(status) => self.status = status,
            ShellAction::SubmitInput(_) | ShellAction::SubmitSecret => {}
            ShellAction::Quit => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn apply_input_action(&mut self, action: InputAction) -> InputOutcome {
        use InputAction::*;

        match action {
            Quit => return InputOutcome::Quit,
            Submit => return InputOutcome::Submit,
            ToggleHelp => self.help.toggle(),
            HelpPageUp => self.help.scroll_up(5),
            HelpPageDown => self.help.scroll_down(5),
            MoveHome => self.composer.move_home(),
            MoveHomeSelecting => self.composer.move_home_selecting(),
            MoveEnd => self.composer.move_end(),
            MoveEndSelecting => self.composer.move_end_selecting(),
            MoveLeft => {
                self.composer.move_left();
            }
            MoveLeftSelecting => {
                self.composer.move_left_selecting();
            }
            MoveRight => {
                self.composer.move_right();
            }
            MoveRightSelecting => {
                self.composer.move_right_selecting();
            }
            MoveWordLeft => self.composer.move_word_left(),
            MoveWordLeftSelecting => self.composer.move_word_left_selecting(),
            MoveWordRight => self.composer.move_word_right(),
            MoveWordRightSelecting => self.composer.move_word_right_selecting(),
            MoveUp => {
                if !self.composer.move_up()
                    && let Some(text) = self.history.previous_entry(self.composer.text())
                {
                    self.composer.set_text(&text);
                }
            }
            MoveUpSelecting => {
                self.composer.move_up_selecting();
            }
            MoveDown => {
                if !self.composer.move_down()
                    && let Some(text) = self.history.next_entry()
                {
                    self.composer.set_text(&text);
                }
            }
            MoveDownSelecting => {
                self.composer.move_down_selecting();
            }
            HistoryPrevious => {
                if let Some(text) = self.history.previous_entry(self.composer.text()) {
                    self.composer.set_text(&text);
                }
            }
            HistoryNext => {
                if let Some(text) = self.history.next_entry() {
                    self.composer.set_text(&text);
                }
            }
            Tab => {
                if (self.composer.is_empty() || self.history.is_navigating())
                    && let Some(text) = self.history.previous_entry(self.composer.text())
                {
                    self.composer.set_text(&text);
                }
            }
            DeleteWordLeft => {
                self.composer.delete_word_left();
            }
            DeleteToStart => {
                self.composer.delete_to_start();
            }
            DeleteToEnd => {
                self.composer.delete_to_end();
            }
            Undo => {
                self.composer.undo();
            }
            Redo => {
                self.composer.redo();
            }
            InsertNewline => self.composer.insert_char('\n'),
            InsertChar(ch) => self.composer.insert_char(ch),
            Backspace => {
                self.composer.backspace();
            }
            Delete => {
                self.composer.delete();
            }
            Escape => {
                if self.secret {
                    self.secret = false;
                    self.composer.set_sensitive(false);
                    self.status = "password input cancelled".to_owned();
                } else if self.composer.selection_range().is_some() {
                    self.composer.clear_selection();
                } else {
                    self.composer.clear();
                }
            }
        }
        InputOutcome::Continue
    }

    pub(super) fn tick_busy(&mut self) -> bool {
        if self.ready || self.config.busy_frames.len() <= 1 {
            return false;
        }
        self.busy_ticks = (self.busy_ticks + 1) % BUSY_TICKS_PER_FRAME;
        if self.busy_ticks != 0 {
            return false;
        }
        self.busy_frame = self.busy_frame.wrapping_add(1);
        true
    }

    pub(super) fn apply_stream_chunk(&mut self, chunk: &str) -> Result<(), Box<dyn Error>> {
        self.stream.push_chunk(chunk);
        let complete = self.stream.take_complete();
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
        self.last_transcript_blank = lines.last().is_some_and(|line| is_blank_line(line));
        let dock = self.compose();
        self.renderer
            .push_history_with_live(&lines, dock.lines, Some(dock.cursor))?;
        Ok(())
    }

    pub(super) fn take_echo_prompt(&mut self) -> Option<LivePrompt> {
        self.prompt.take()
    }

    pub(super) fn echo_prompt(&mut self, prompt: &LivePrompt) -> Result<(), Box<dyn Error>> {
        if self.prompt_echo != PromptEchoPolicy::Off {
            self.push_text(&prompt.text)?;
        }
        Ok(())
    }

    fn mode(&self) -> &'static str {
        if self.character_mode {
            "character"
        } else if self.secret {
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
                ("status", &self.status),
                ("mode", self.mode()),
                ("prompt", self.prompt.text().unwrap_or("")),
            ],
        )
    }

    pub(super) fn input_leader_text(&self) -> String {
        self.expand(&self.config.input_leader)
    }

    pub(super) fn split_input(&self, line: &str) -> Vec<String> {
        split_compound_input(line, self.config.compound_delimiter)
    }

    fn status_text(&self) -> String {
        self.expand(&self.config.status)
    }

    pub(super) fn banner_text(&self) -> String {
        self.expand(&self.config.banner)
    }

    fn busy_indicator(&self) -> Option<&str> {
        if self.ready {
            return None;
        }
        let frames = &self.config.busy_frames;
        frames
            .get(self.busy_frame % frames.len().max(1))
            .map(String::as_str)
    }

    pub(super) fn compose(&mut self) -> DockView {
        let size = self.renderer.size();
        let width = size.cols as usize;
        let leader = if self.secret {
            self.expand(&self.config.secret_leader)
        } else {
            self.input_leader_text()
        };
        let composer = if self.character_mode {
            ComposerView {
                lines: Vec::new(),
                cursor: LiveCursor { row: 0, col: 0 },
            }
        } else if self.secret {
            self.composer.render_masked(&leader, width, '*')
        } else {
            self.composer.render(&leader, width)
        };
        let status = self.status_text();
        let top = &self.config.chrome.top;
        let mut right = self.expand(&top.right);
        if let Some(indicator) = self.busy_indicator() {
            if !right.is_empty() {
                right.push(' ');
            }
            right.push_str(indicator);
        }
        let top = RuleChrome {
            fill: top.fill.clone(),
            left: self.expand(&top.left),
            center: self.expand(&top.center),
            right,
            style: top.style.clone(),
        };
        let bottom = self.config.chrome.bottom.as_ref().map(|bottom| RuleChrome {
            fill: bottom.fill.clone(),
            left: self.expand(&bottom.left),
            center: self.expand(&bottom.center),
            right: self.expand(&bottom.right),
            style: bottom.style.clone(),
        });
        let chrome = DockChrome {
            blank_before: blank_leader(self.config.chrome.blank_before, self.last_transcript_blank),
            top,
            bottom,
        };
        render_dock(
            width,
            size.rows as usize,
            DockContent {
                stream_partial: self.stream.partial(),
                help: &mut self.help,
                composer,
                status: &status,
                character_mode: self.character_mode,
                chrome,
            },
        )
    }
}

fn combine_prompt_input(prompt: &str, input: &str) -> String {
    let mut line = prompt.to_owned();
    if !line.chars().next_back().is_some_and(char::is_whitespace) {
        line.push(' ');
    }
    line.push_str(input);
    line
}

fn blank_leader(configured: bool, transcript_ends_blank: bool) -> bool {
    configured && !transcript_ends_blank
}

fn is_blank_line(line: &str) -> bool {
    display_width(line) == 0
}

/// Fixed transcript marker. The configurable dock prompt must not leak into history.
const TRANSCRIPT_PROMPT: &str = "\x1b[36m>\x1b[0m ";

fn split_compound_input(line: &str, delimiter: char) -> Vec<String> {
    if !line.contains(delimiter) {
        return vec![line.to_owned()];
    }
    line.split(delimiter)
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(super) fn echo_plan(
    policy: PromptEchoPolicy,
    prompt: Option<&LivePrompt>,
    input: &str,
) -> (Option<String>, String) {
    let local = format!("{TRANSCRIPT_PROMPT}{input}");
    match (policy, prompt) {
        (PromptEchoPolicy::Inline, Some(prompt)) => {
            (None, combine_prompt_input(&prompt.text, input))
        }
        (PromptEchoPolicy::Separate, Some(prompt)) => (Some(prompt.text.clone()), local),
        _ => (None, local),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_tracker_suppresses_only_the_committed_generation() {
        let mut tracker = PromptTracker::default();
        let prompt = |generation| Prompt {
            text: "HP: 100>".to_owned(),
            generation,
        };

        tracker.receive(prompt(4));
        assert_eq!(tracker.text(), Some("HP: 100>"));

        let live = tracker.take().unwrap();
        assert_eq!(live.generation, 4);
        assert!(tracker.is_committed(4));
        assert!(!tracker.is_committed(5));

        tracker.receive(prompt(4));
        assert_eq!(tracker.text(), None);

        tracker.receive(prompt(5));
        assert_eq!(tracker.text(), Some("HP: 100>"));
    }

    #[test]
    fn compound_input_splits_trimmed_nonempty_segments() {
        assert_eq!(
            split_compound_input("look; score ; ;say hi", ';'),
            ["look", "score", "say hi"]
        );
        assert_eq!(split_compound_input("say hi", ';'), ["say hi"]);
        assert!(split_compound_input(" ; ", ';').is_empty());
    }

    #[test]
    fn blank_leader_is_skipped_after_blank_transcript() {
        assert!(blank_leader(true, false));
        assert!(!blank_leader(true, true));
        assert!(!blank_leader(false, false));
        assert!(is_blank_line(""));
        assert!(is_blank_line("\x1b[0m"));
        assert!(!is_blank_line("text"));
    }

    #[test]
    fn echo_policy_plans_inline_separate_and_off() {
        let prompt = LivePrompt {
            text: "HP: 100>".to_owned(),
            generation: 1,
        };
        assert_eq!(
            echo_plan(PromptEchoPolicy::Inline, Some(&prompt), "look"),
            (None, "HP: 100> look".to_owned())
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Separate, Some(&prompt), "look"),
            (
                Some("HP: 100>".to_owned()),
                format!("{TRANSCRIPT_PROMPT}look")
            )
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Off, Some(&prompt), "look"),
            (None, format!("{TRANSCRIPT_PROMPT}look"))
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Inline, None, "look"),
            (None, format!("{TRANSCRIPT_PROMPT}look"))
        );
    }
}
