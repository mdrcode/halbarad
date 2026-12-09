//! Editable input state and input-only behavior.

use halbarad_engine::PromptEchoPolicy;
use halbarad_input::{Completion, Composer, InputHistory};

use crate::prompt::PromptTracker;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InputOutcome {
    Continue,
    Quit,
    Submit,
}

pub(crate) struct InputState {
    pub(crate) composer: Composer,
    pub(crate) history: InputHistory,
    pub(crate) prompt: PromptTracker,
    pub(crate) prompt_echo: PromptEchoPolicy,
    pub(crate) secret: bool,
    pub(crate) character_mode: bool,
    pub(crate) completion: Option<Completion>,
}

impl InputState {
    pub(crate) fn new() -> Self {
        Self {
            composer: Composer::new(),
            history: InputHistory::new(),
            prompt: PromptTracker::default(),
            prompt_echo: PromptEchoPolicy::default(),
            secret: false,
            character_mode: false,
            completion: None,
        }
    }

    pub(super) fn has_completion(&self, completions: &[String]) -> bool {
        Completion::from_sources(
            self.composer.text(),
            self.composer.cursor(),
            completions.iter().map(String::as_str),
            self.history.entries(),
        )
        .is_some()
    }

    pub(super) fn complete(&mut self, completions: &[String]) {
        if let Some(completion) = self.completion.as_mut() {
            let (range, candidate) = completion.select_next();
            self.composer.replace_range(range, &candidate);
            return;
        }

        let Some(mut completion) = Completion::from_sources(
            self.composer.text(),
            self.composer.cursor(),
            completions.iter().map(String::as_str),
            self.history.entries(),
        ) else {
            return;
        };
        let (range, candidate) = completion.select_next();
        self.composer.replace_range(range, &candidate);
        self.completion = Some(completion);
    }

    pub(super) fn mode(&self) -> &'static str {
        if self.character_mode {
            "character"
        } else if self.secret {
            "secret"
        } else {
            "line"
        }
    }

    pub(super) fn prompt_text(&self) -> &str {
        self.prompt.text().unwrap_or("")
    }
}
