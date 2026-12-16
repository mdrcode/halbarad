//! Editable input state and input-only behavior.

use halbarad_input::{Completion, Composer, InputHistory};

use crate::prompt::PromptTracker;
use crate::prompt_echo::PromptEchoPolicy;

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
    history_recalled: bool,
    history_draft_recalled: bool,
    preview_suppressed: Option<String>,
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
            history_recalled: false,
            history_draft_recalled: false,
            preview_suppressed: None,
        }
    }

    pub(crate) fn take_history_recalled(&mut self) -> bool {
        std::mem::replace(&mut self.history_recalled, false)
    }

    pub(crate) fn reset_history_recalled(&mut self) {
        self.history_recalled = false;
        self.history_draft_recalled = false;
    }

    pub(crate) fn history_recalled(&self) -> bool {
        self.history_recalled
    }

    pub(crate) fn restore_history_recalled(&mut self, recalled: bool) {
        self.history_recalled = recalled;
    }

    pub(crate) fn reset_transient(&mut self) {
        self.completion = None;
        self.history.reset_navigation();
        self.preview_suppressed = None;
        self.history_recalled = false;
        self.history_draft_recalled = false;
    }

    pub(crate) fn reset_session(&mut self) {
        self.secret = false;
        self.character_mode = false;
        self.composer.set_sensitive(false);
        self.completion = None;
        self.history.reset_navigation();
        self.prompt.reset();
        self.reset_transient();
    }

    pub(crate) fn recall_previous(&mut self) {
        let was_navigating = self.history.is_navigating();
        let draft_recalled = self.history_recalled;
        if let Some(text) = self.history.previous_entry(self.composer.text()) {
            if !was_navigating {
                self.history_draft_recalled = draft_recalled;
            }
            self.history_recalled = true;
            self.composer.set_text(&text);
        }
    }

    pub(crate) fn recall_next(&mut self) {
        if let Some(text) = self.history.next_entry() {
            self.history_recalled = if self.history.is_navigating() {
                true
            } else {
                self.history_draft_recalled
            };
            self.composer.set_text(&text);
        }
    }

    pub(crate) fn replace_history(&mut self, entries: Vec<String>) {
        self.history.replace_entries(entries);
        self.reset_transient();
    }

    pub(super) fn tab(&mut self, completions: &[String]) {
        if self.composer.is_empty() {
            self.completion = None;
            self.preview_suppressed = None;
            self.recall_previous();
            return;
        }
        if self.completion.is_some() {
            self.complete(completions);
            return;
        }
        if self.history.is_navigating() {
            self.recall_previous();
            return;
        }
        self.preview_suppressed = None;
        self.complete(completions);
    }

    pub(super) fn refresh_preview(&mut self, completions: &[String], min_chars: usize) {
        if min_chars == 0 || self.secret || self.character_mode || self.history.is_navigating() {
            self.completion = None;
            return;
        }
        let Some(token) = Completion::token(self.composer.text(), self.composer.cursor()) else {
            self.completion = None;
            self.preview_suppressed = None;
            return;
        };
        let key = token.to_lowercase();
        if self.preview_suppressed.as_deref() == Some(key.as_str()) {
            self.completion = None;
            return;
        }
        self.preview_suppressed = None;
        if Completion::token_graphemes(self.composer.text(), self.composer.cursor())
            .unwrap_or_default()
            < min_chars
        {
            self.completion = None;
            return;
        }
        if self.completion.is_some() {
            return;
        }
        self.completion = Completion::from_sources(
            self.composer.text(),
            self.composer.cursor(),
            completions.iter().map(String::as_str),
            self.history.entries(),
        );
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
        if completion.candidates().len() == 1 {
            let (range, candidate) = completion.select_next();
            self.composer.replace_range(range, &candidate);
            self.completion = Some(completion);
            return;
        }
        let prefix = completion.common_prefix();
        if prefix.len() > completion.original().len() {
            let (range, text) = completion.accept_prefix(&prefix);
            self.composer.replace_range(range, &text);
        }
        self.completion = Some(completion);
    }

    pub(super) fn cancel_completion(&mut self) -> bool {
        let Some(completion) = self.completion.take() else {
            return false;
        };
        let (range, original) = completion.cancel();
        self.composer.replace_range(range, &original);
        self.preview_suppressed =
            Completion::token(self.composer.text(), self.composer.cursor()).map(str::to_lowercase);
        true
    }

    pub(super) fn clear_preview_suppression(&mut self) {
        self.preview_suppressed = None;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_on_empty_line_uses_history_only() {
        let mut input = InputState::new();
        input.history.record("look");
        input.history.record("loot");

        input.tab(&[]);
        assert_eq!(input.composer.text(), "loot");
        assert!(input.completion.is_none());
        input.tab(&[]);
        assert_eq!(input.composer.text(), "look");
        assert!(input.completion.is_none());
    }

    #[test]
    fn tab_on_nonempty_line_never_falls_back_to_history() {
        let mut input = InputState::new();
        input.history.record("look");
        input.composer.set_text("zzz");

        input.tab(&[]);
        assert_eq!(input.composer.text(), "zzz");
        assert!(input.completion.is_none());
    }

    #[test]
    fn empty_line_clears_stale_completion_and_uses_history() {
        let mut input = InputState::new();
        input.history.record("look");
        input.composer.set_text("lo");
        input.tab(&["look".to_owned()]);
        assert!(input.completion.is_some());

        input.composer.clear();
        input.tab(&[]);
        assert!(input.completion.is_none());
        assert_eq!(input.composer.text(), "look");
    }

    #[test]
    fn whitespace_only_line_does_not_complete() {
        let mut input = InputState::new();
        input.history.record("look");
        input.composer.set_text(" ");

        input.tab(&[]);
        assert_eq!(input.composer.text(), " ");
        assert!(input.completion.is_none());
    }

    #[test]
    fn preview_requires_threshold_and_candidates() {
        let mut input = InputState::new();
        input.history.record("north");

        input.composer.set_text("nor");
        input.refresh_preview(&[], 4);
        assert!(input.completion.is_none());

        input.composer.set_text("nort");
        input.refresh_preview(&[], 4);
        assert!(input.completion.is_some());
        assert_eq!(input.composer.text(), "nort");
    }

    #[test]
    fn preview_is_suppressed_until_the_token_changes() {
        let mut input = InputState::new();
        input.history.record("north");
        input.composer.set_text("nort");
        input.refresh_preview(&[], 4);
        assert!(input.cancel_completion());

        input.refresh_preview(&[], 4);
        assert!(input.completion.is_none());

        input.composer.set_text("nortx");
        input.refresh_preview(&[], 4);
        assert!(input.completion.is_none());

        input.composer.set_text("nort");
        input.refresh_preview(&[], 4);
        assert!(input.completion.is_some());
    }

    #[test]
    fn preview_is_disabled_in_secret_and_character_modes() {
        let mut input = InputState::new();
        input.history.record("north");
        input.composer.set_text("nort");

        input.secret = true;
        input.refresh_preview(&[], 4);
        assert!(input.completion.is_none());

        input.secret = false;
        input.character_mode = true;
        input.refresh_preview(&[], 4);
        assert!(input.completion.is_none());
    }

    #[test]
    fn tab_accepts_a_preview_without_prior_insertion() {
        let mut input = InputState::new();
        input.history.record("north");
        input.composer.set_text("nort");
        input.refresh_preview(&[], 4);
        assert_eq!(input.composer.text(), "nort");

        input.tab(&[]);
        assert_eq!(input.composer.text(), "north");
    }

    #[test]
    fn tab_extends_common_prefix_then_cycles_and_cancels() {
        let mut input = InputState::new();
        input.history.record("hello");
        input.history.record("help");
        input.composer.set_text("he");

        input.tab(&[]);
        assert_eq!(input.composer.text(), "hel");
        assert!(input.completion.is_some());

        input.tab(&[]);
        assert_eq!(input.composer.text(), "hello");
        input.tab(&[]);
        assert_eq!(input.composer.text(), "help");

        assert!(input.cancel_completion());
        assert_eq!(input.composer.text(), "he");
        assert!(input.completion.is_none());
    }

    #[test]
    fn history_tab_marks_recalled_history_and_replacement_resets_navigation() {
        let mut input = InputState::new();
        input.history.record("look");

        input.tab(&[]);
        assert_eq!(input.composer.text(), "look");
        assert!(input.take_history_recalled());
        assert!(!input.take_history_recalled());

        input.replace_history(vec!["north".to_owned(), "south".to_owned()]);
        assert_eq!(input.composer.text(), "look");
        assert!(!input.history.is_navigating());
        assert_eq!(
            input.history.entries().collect::<Vec<_>>(),
            ["north", "south"]
        );
    }

    #[test]
    fn empty_history_replacement_clears_previous_navigation() {
        let mut input = InputState::new();
        input.history.record("look");
        input.tab(&[]);
        assert_eq!(input.composer.text(), "look");

        input.replace_history(Vec::new());
        assert!(input.history.is_empty());
        assert!(!input.history.is_navigating());
        assert_eq!(input.history.previous_entry(input.composer.text()), None);
    }
}
