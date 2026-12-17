//! Input editing model: composer, history, completion, and recall provenance.

use std::mem;

use crate::{Completion, Composer, InputHistory};

/// Editable input session shared by the shell and its future input surfaces.
#[derive(Debug, Default)]
pub struct InputModel {
    composer: Composer,
    history: InputHistory,
    completion: Option<Completion>,
    history_recalled: bool,
    history_draft_recalled: bool,
    preview_suppressed: Option<String>,
}

impl InputModel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn composer(&self) -> &Composer {
        &self.composer
    }

    pub fn completion(&self) -> Option<&Completion> {
        self.completion.as_ref()
    }

    pub fn text(&self) -> &str {
        self.composer.text()
    }

    pub fn is_empty(&self) -> bool {
        self.composer.is_empty()
    }

    pub fn has_selection(&self) -> bool {
        self.composer.selection_range().is_some()
    }

    pub fn history_entries(&self) -> impl Iterator<Item = &str> {
        self.history.entries()
    }

    pub fn is_history_navigating(&self) -> bool {
        self.history.is_navigating()
    }

    pub fn set_text(&mut self, text: &str) {
        self.composer.set_text(text);
    }

    pub fn clear(&mut self) {
        self.composer.clear();
    }

    pub fn clear_selection(&mut self) {
        self.composer.clear_selection();
    }

    pub fn set_sensitive(&mut self, sensitive: bool) {
        self.composer.set_sensitive(sensitive);
    }

    pub fn take(&mut self) -> String {
        self.composer.take()
    }

    /// Run a composer edit, ending completion and history navigation first.
    pub fn edit<R>(&mut self, edit: impl FnOnce(&mut Composer) -> R) -> R {
        self.completion = None;
        self.history.reset_navigation();
        edit(&mut self.composer)
    }

    /// Insert pasted text without letting stale completion or history state survive.
    pub fn paste(&mut self, text: &str) {
        self.completion = None;
        self.history.reset_navigation();
        self.composer.insert_paste(text);
    }

    /// Prepare the current composer line for submission without losing recall provenance.
    pub fn prepare_submit(&mut self) {
        self.completion = None;
        self.history.reset_navigation();
        self.clear_preview_suppression();
    }

    pub fn reset_transient(&mut self) {
        self.completion = None;
        self.history.reset_navigation();
        self.preview_suppressed = None;
        self.history_recalled = false;
        self.history_draft_recalled = false;
    }

    pub fn reset_session(&mut self) {
        self.composer.set_sensitive(false);
        self.reset_transient();
    }

    pub fn clear_completion(&mut self) {
        self.completion = None;
    }

    pub fn clear_recall_if_empty(&mut self) {
        if self.composer.is_empty() {
            self.history_recalled = false;
            self.history_draft_recalled = false;
        }
    }

    pub fn take_recalled_history(&mut self) -> bool {
        mem::replace(&mut self.history_recalled, false)
    }

    pub fn record_history(&mut self, entry: &str) {
        self.history.record(entry);
    }

    /// Replace persisted history while preserving recall provenance for the current composer.
    pub fn replace_history(&mut self, entries: impl IntoIterator<Item = String>) {
        let recalled = self.history_recalled;
        self.history.replace_entries(entries);
        self.reset_transient();
        self.history_recalled = recalled;
    }

    pub fn recall_previous(&mut self) {
        self.completion = None;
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

    pub fn recall_next(&mut self) {
        self.completion = None;
        if let Some(text) = self.history.next_entry() {
            self.history_recalled = if self.history.is_navigating() {
                true
            } else {
                self.history_draft_recalled
            };
            self.composer.set_text(&text);
        }
    }

    pub fn move_up(&mut self) {
        self.completion = None;
        if self.composer.move_up() {
            self.history.reset_navigation();
        } else {
            self.recall_previous();
        }
    }

    pub fn move_down(&mut self) {
        self.completion = None;
        if self.composer.move_down() {
            self.history.reset_navigation();
        } else {
            self.recall_next();
        }
    }

    pub fn tab(&mut self, completions: &[String]) {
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

    pub fn refresh_preview(&mut self, completions: &[String], min_chars: usize, enabled: bool) {
        if !enabled || min_chars == 0 || self.history.is_navigating() {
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

    fn complete(&mut self, completions: &[String]) {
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

    pub fn cancel_completion(&mut self) -> bool {
        let Some(completion) = self.completion.take() else {
            return false;
        };
        let (range, original) = completion.cancel();
        self.composer.replace_range(range, &original);
        self.preview_suppressed =
            Completion::token(self.composer.text(), self.composer.cursor()).map(str::to_lowercase);
        true
    }

    pub fn clear_preview_suppression(&mut self) {
        self.preview_suppressed = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_on_empty_line_uses_history_only() {
        let mut input = InputModel::new();
        input.record_history("look");
        input.record_history("loot");

        input.tab(&[]);
        assert_eq!(input.text(), "loot");
        assert!(input.completion.is_none());
        input.tab(&[]);
        assert_eq!(input.text(), "look");
        assert!(input.completion.is_none());
    }

    #[test]
    fn tab_on_nonempty_line_never_falls_back_to_history() {
        let mut input = InputModel::new();
        input.record_history("look");
        input.set_text("zzz");

        input.tab(&[]);
        assert_eq!(input.text(), "zzz");
        assert!(input.completion.is_none());
    }

    #[test]
    fn empty_line_clears_stale_completion_and_uses_history() {
        let mut input = InputModel::new();
        input.record_history("look");
        input.set_text("lo");
        input.tab(&["look".to_owned()]);
        assert!(input.completion.is_some());

        input.clear();
        input.tab(&[]);
        assert!(input.completion.is_none());
        assert_eq!(input.text(), "look");
    }

    #[test]
    fn whitespace_only_line_does_not_complete() {
        let mut input = InputModel::new();
        input.record_history("look");
        input.set_text(" ");

        input.tab(&[]);
        assert_eq!(input.text(), " ");
        assert!(input.completion.is_none());
    }

    #[test]
    fn preview_requires_threshold_and_candidates() {
        let mut input = InputModel::new();
        input.record_history("north");

        input.set_text("nor");
        input.refresh_preview(&[], 4, true);
        assert!(input.completion.is_none());

        input.set_text("nort");
        input.refresh_preview(&[], 4, true);
        assert!(input.completion.is_some());
        assert_eq!(input.text(), "nort");
    }

    #[test]
    fn preview_is_suppressed_until_the_token_changes() {
        let mut input = InputModel::new();
        input.record_history("north");
        input.set_text("nort");
        input.refresh_preview(&[], 4, true);
        assert!(input.cancel_completion());

        input.refresh_preview(&[], 4, true);
        assert!(input.completion.is_none());

        input.set_text("nortx");
        input.refresh_preview(&[], 4, true);
        assert!(input.completion.is_none());

        input.set_text("nort");
        input.refresh_preview(&[], 4, true);
        assert!(input.completion.is_some());
    }

    #[test]
    fn preview_is_disabled_when_completion_is_off() {
        let mut input = InputModel::new();
        input.record_history("north");
        input.set_text("nort");

        input.refresh_preview(&[], 4, false);
        assert!(input.completion.is_none());
    }

    #[test]
    fn tab_accepts_a_preview_without_prior_insertion() {
        let mut input = InputModel::new();
        input.record_history("north");
        input.set_text("nort");
        input.refresh_preview(&[], 4, true);
        assert_eq!(input.text(), "nort");

        input.tab(&[]);
        assert_eq!(input.text(), "north");
    }

    #[test]
    fn tab_extends_common_prefix_then_cycles_and_cancels() {
        let mut input = InputModel::new();
        input.record_history("hello");
        input.record_history("help");
        input.set_text("he");

        input.tab(&[]);
        assert_eq!(input.text(), "hel");
        assert!(input.completion.is_some());

        input.tab(&[]);
        assert_eq!(input.text(), "hello");
        input.tab(&[]);
        assert_eq!(input.text(), "help");

        assert!(input.cancel_completion());
        assert_eq!(input.text(), "he");
        assert!(input.completion.is_none());
    }

    #[test]
    fn history_tab_marks_recalled_history_and_replacement_resets_navigation() {
        let mut input = InputModel::new();
        input.record_history("look");

        input.tab(&[]);
        assert_eq!(input.text(), "look");
        assert!(input.take_recalled_history());
        assert!(!input.take_recalled_history());

        input.replace_history(vec!["north".to_owned(), "south".to_owned()]);
        assert_eq!(input.text(), "look");
        assert!(!input.is_history_navigating());
        assert_eq!(
            input.history_entries().collect::<Vec<_>>(),
            ["north", "south"]
        );
    }

    #[test]
    fn empty_history_replacement_clears_previous_navigation() {
        let mut input = InputModel::new();
        input.record_history("look");
        input.tab(&[]);
        assert_eq!(input.text(), "look");

        input.replace_history(Vec::new());
        assert!(input.history.is_empty());
        assert!(!input.is_history_navigating());
        let text = input.text().to_owned();
        assert_eq!(input.history.previous_entry(&text), None);
    }

    #[test]
    fn history_replacement_preserves_pending_recall_provenance() {
        let mut input = InputModel::new();
        input.record_history("look");
        input.recall_previous();
        assert!(input.history_recalled);

        input.replace_history(["north".to_owned()]);
        assert!(input.take_recalled_history());
        assert!(!input.is_history_navigating());
    }

    #[test]
    fn history_collapses_consecutive_duplicates_from_load_and_local_input() {
        let mut input = InputModel::new();
        input.replace_history(["north", "north", "south"].map(str::to_owned));
        input.record_history("south");
        input.record_history("south");
        input.record_history("north");

        assert_eq!(
            input.history_entries().collect::<Vec<_>>(),
            ["north", "south", "north"]
        );
    }
}
