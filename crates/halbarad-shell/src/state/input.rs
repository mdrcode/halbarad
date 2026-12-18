//! Shell input state: input model plus prompt and terminal-mode ownership.

use halbarad_input::{CompletionPreviewConfig, InputModel, InputSyntax};

use crate::prompt::PromptTracker;
use crate::prompt_echo::PromptEchoPolicy;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InputOutcome {
    Continue,
    Quit,
    Submit,
}

pub(crate) struct InputState {
    pub(crate) model: InputModel,
    pub(crate) prompt: PromptTracker,
    pub(crate) prompt_echo: PromptEchoPolicy,
    pub(crate) secret: bool,
    pub(crate) character_mode: bool,
}

impl InputState {
    pub(crate) fn new() -> Self {
        Self {
            model: InputModel::new(),
            prompt: PromptTracker::default(),
            prompt_echo: PromptEchoPolicy::default(),
            secret: false,
            character_mode: false,
        }
    }

    pub(crate) fn reset_session(&mut self) {
        self.secret = false;
        self.character_mode = false;
        self.model.reset_session();
        self.prompt.reset();
    }

    pub(super) fn refresh_preview(
        &mut self,
        syntax: &InputSyntax,
        preview: CompletionPreviewConfig,
        limit_per_set: usize,
    ) {
        let enabled = !self.secret && !self.character_mode;
        self.model
            .refresh_preview(syntax, preview, limit_per_set, enabled);
    }

    pub(super) fn mode(&self) -> &'static str {
        if self.character_mode {
            "character"
        } else if self.secret {
            "secret"
        } else if self.model.is_history_searching() {
            "search"
        } else {
            "line"
        }
    }

    pub(super) fn prompt_text(&self) -> &str {
        self.prompt.text().unwrap_or("")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_is_disabled_in_secret_and_character_modes() {
        let mut input = InputState::new();
        let syntax = InputSyntax::new(';');
        input.model.record_history("north", &syntax);
        input.model.set_text("nort");

        input.secret = true;
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8);
        assert!(input.model.completion().is_none());

        input.secret = false;
        input.character_mode = true;
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8);
        assert!(input.model.completion().is_none());
    }
}
