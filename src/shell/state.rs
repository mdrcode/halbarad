use std::error::Error;

use halbarad_renderer::{
    Composer, ComposerView, CrosstermTerminal, HelpPane, InputHistory, LiveCursor, PinnedRenderer,
    StreamBuffer, display_width, wrap_to_width,
};

use halbarad_connection::Prompt;
use halbarad_engine::{PromptEchoPolicy, ShellAction};

const PROMPT: &str = "\x1b[36m>\x1b[0m ";
const SECRET_PROMPT: &str = "\x1b[35mpassword>\x1b[0m ";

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
}

impl ShellState {
    pub(super) fn new(endpoint: &str, help: Vec<String>) -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            renderer: PinnedRenderer::new(CrosstermTerminal::new())?,
            composer: Composer::new(),
            history: InputHistory::new(),
            help: HelpPane::new(help),
            stream: StreamBuffer::new(),
            prompt: PromptTracker::default(),
            prompt_echo: PromptEchoPolicy::default(),
            secret: false,
            character_mode: false,
            status: format!("connected: {endpoint}"),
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
                    self.renderer.push_history(&remaining)?;
                }
            }
            ShellAction::Status(status) => self.status = status,
            ShellAction::SubmitInput(_) | ShellAction::SubmitSecret => {}
            ShellAction::Quit => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn apply_stream_chunk(&mut self, chunk: &str) -> Result<(), Box<dyn Error>> {
        self.stream.push_chunk(chunk);
        let complete = self.stream.take_complete();
        if !complete.is_empty() {
            self.renderer.push_history(&complete)?;
        }
        Ok(())
    }

    pub(super) fn push_text(&mut self, text: &str) -> Result<(), Box<dyn Error>> {
        let lines = text
            .split('\n')
            .map(|line| line.trim_end_matches('\r').to_owned())
            .collect::<Vec<_>>();
        self.renderer.push_history(&lines)?;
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

    pub(super) fn compose(&mut self) -> (Vec<String>, LiveCursor) {
        let width = self.renderer.size().cols as usize;
        let prompt = if self.secret { SECRET_PROMPT } else { PROMPT };
        let view = if self.character_mode {
            ComposerView {
                lines: Vec::new(),
                cursor: LiveCursor { row: 0, col: 0 },
            }
        } else if self.secret {
            self.composer.render_masked(prompt, width, '*')
        } else {
            self.composer.render(prompt, width)
        };

        let partial = self.stream.partial();
        let stream_rows = if partial.is_empty() {
            Vec::new()
        } else {
            wrap_to_width(partial, width)
        };
        let prompt_rows = self
            .prompt
            .text()
            .map(|prompt| wrap_to_width(prompt, width))
            .unwrap_or_default();

        let reserved = stream_rows.len() + prompt_rows.len() + view.lines.len() + 1;
        let max_help = (self.renderer.size().rows as usize).saturating_sub(reserved + 1);
        let help_rows = self.help.render(width, max_help);
        let (cursor_row, cursor_col) = if self.character_mode {
            if let Some(last) = prompt_rows.last() {
                (
                    stream_rows.len() + prompt_rows.len().saturating_sub(1),
                    display_width(last),
                )
            } else if let Some(last) = stream_rows.last() {
                (stream_rows.len().saturating_sub(1), display_width(last))
            } else if let Some(last) = help_rows.last() {
                (
                    stream_rows.len() + prompt_rows.len() + help_rows.len().saturating_sub(1),
                    display_width(last),
                )
            } else {
                (0, 0)
            }
        } else {
            (
                stream_rows.len() + prompt_rows.len() + help_rows.len() + view.cursor.row as usize,
                view.cursor.col as usize,
            )
        };

        let mut live = stream_rows;
        live.extend(prompt_rows);
        live.extend(help_rows);
        live.extend(view.lines);
        live.push(format!("\x1b[2m{}\x1b[0m", self.status));

        (
            live,
            LiveCursor {
                row: cursor_row as u16,
                col: cursor_col as u16,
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

pub(super) fn echo_plan(
    policy: PromptEchoPolicy,
    prompt: Option<&LivePrompt>,
    input: &str,
) -> (Option<String>, String) {
    let local = format!("{PROMPT}{input}");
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
            (Some("HP: 100>".to_owned()), format!("{PROMPT}look"))
        );
        assert_eq!(
            echo_plan(PromptEchoPolicy::Off, Some(&prompt), "look"),
            (None, format!("{PROMPT}look"))
        );
    }
}
