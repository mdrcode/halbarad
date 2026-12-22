//! Input editing model: composer, history, word completion, and recall provenance.

use std::mem;

use unicode_segmentation::UnicodeSegmentation;

use crate::search::HistorySearch;
use crate::{
    Completer, Completion, CompletionHint, CompletionRequest, Composer, ComposerView, InputHistory,
    InputSyntax,
};

/// Automatic completion preview policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompletionPreviewConfig {
    pub ghost: bool,
    pub ghost_first_word_chars: usize,
    pub ghost_nth_word_chars: usize,
    pub carousel: bool,
    pub carousel_chars: usize,
}

impl Default for CompletionPreviewConfig {
    fn default() -> Self {
        Self {
            ghost: true,
            ghost_first_word_chars: 2,
            ghost_nth_word_chars: 1,
            carousel: true,
            carousel_chars: 5,
        }
    }
}

/// Editable input session shared by the shell and its future input surfaces.
#[derive(Debug, Default)]
pub struct InputModel {
    composer: Composer,
    history: InputHistory,
    completer: Completer,
    completion: Option<Completion>,
    hints: Vec<CompletionHint>,
    history_recalled: bool,
    history_draft_recalled: bool,
    preview_suppressed: Option<String>,
    search: Option<HistorySearch>,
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

    pub fn is_history_searching(&self) -> bool {
        self.search.is_some()
    }

    pub fn history_search_query(&self) -> Option<&str> {
        self.search.as_ref().map(HistorySearch::query)
    }

    pub fn history_search_failed(&self) -> bool {
        self.search.as_ref().is_some_and(HistorySearch::is_failed)
    }

    /// Render the active search match, or the composer when not searching.
    pub fn render(&self, leader: &str, width: usize) -> ComposerView {
        let Some(search) = &self.search else {
            let ghost = self.ghost_suffix();
            return self
                .composer
                .render_with_ghost(leader, width, ghost.as_deref());
        };
        let Some(text) = search.displayed_entry(&self.history) else {
            return Composer::render_text(leader, width, "", 0, None);
        };
        let highlight = search.highlight();
        let cursor = highlight.as_ref().map_or(0, |range| range.start);
        Composer::render_text(leader, width, text, cursor, highlight)
    }

    fn ghost_suffix(&self) -> Option<String> {
        if self.composer.is_sensitive()
            || self.has_selection()
            || self.composer.cursor() != self.composer.text().len()
        {
            return None;
        }
        self.completion
            .as_ref()?
            .preview_suffix(self.composer.text())
    }

    pub fn set_text(&mut self, text: &str) {
        self.search = None;
        self.composer.set_text(text);
    }

    pub fn clear(&mut self) {
        self.search = None;
        self.composer.clear();
    }

    pub fn clear_selection(&mut self) {
        self.composer.clear_selection();
    }

    pub fn set_sensitive(&mut self, sensitive: bool) {
        self.composer.set_sensitive(sensitive);
    }

    pub fn take(&mut self) -> String {
        self.search = None;
        self.composer.take()
    }

    /// Run a composer edit, ending completion and history navigation first.
    pub fn edit<R>(&mut self, edit: impl FnOnce(&mut Composer) -> R) -> R {
        self.completion = None;
        self.search = None;
        self.history.reset_navigation();
        edit(&mut self.composer)
    }

    /// Insert pasted text without letting stale completion or history state survive.
    pub fn paste(&mut self, text: &str) {
        if let Some(search) = self.search.as_mut() {
            search.push_str(text, &self.history);
            return;
        }
        self.completion = None;
        self.history.reset_navigation();
        self.composer.insert_paste(text);
    }

    /// Prepare the current composer line for submission without losing recall provenance.
    pub fn prepare_submit(&mut self) {
        self.completion = None;
        self.search = None;
        self.history.reset_navigation();
        self.clear_preview_suppression();
    }

    pub fn reset_transient(&mut self) {
        self.completion = None;
        self.search = None;
        self.history.reset_navigation();
        self.preview_suppressed = None;
        self.history_recalled = false;
        self.history_draft_recalled = false;
    }

    pub fn reset_session(&mut self) {
        self.hints.clear();
        self.composer.set_sensitive(false);
        self.reset_transient();
    }

    pub fn clear_completion(&mut self) {
        self.completion = None;
    }

    /// Replace the session's script-supplied completion hints.
    ///
    /// An identical snapshot is a no-op so active Tab/carousel state survives
    /// repeated room updates. A changed snapshot invalidates the active
    /// completion because its candidates may reference removed hints.
    pub fn replace_hints(&mut self, entries: Vec<CompletionHint>) {
        if self.hints == entries {
            return;
        }
        self.hints = entries;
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

    pub fn record_history(&mut self, entry: &str, syntax: &InputSyntax) {
        self.history.record(entry);
        self.completer.learn_input(entry, syntax);
    }

    /// Replace persisted history and rebuild completion vocabulary from it.
    /// Preserves active navigation when the recalled entry is still present.
    pub fn replace_history<'a>(
        &mut self,
        entries: impl IntoIterator<Item = String>,
        syntax: &InputSyntax,
        seed_words: impl IntoIterator<Item = &'a str>,
    ) {
        let navigation = self.history.navigation_snapshot();
        let recalled = self.history_recalled;
        let draft_recalled = self.history_draft_recalled;
        self.history.replace_entries(entries);
        self.reset_transient();
        self.reload_completion(syntax, seed_words);
        self.history_recalled = recalled;
        if let Some(navigation) = navigation
            && self.history.restore_navigation(navigation)
        {
            self.history_draft_recalled = draft_recalled;
        }
    }

    /// Reset learned completion state, seed explicit words, then learn history.
    pub fn reload_completion<'a>(
        &mut self,
        syntax: &InputSyntax,
        seed_words: impl IntoIterator<Item = &'a str>,
    ) {
        self.completion = None;
        self.preview_suppressed = None;
        self.completer.reset();
        for word in seed_words {
            self.completer.learn_word(word);
        }
        self.completer.learn_history(self.history.entries(), syntax);
    }

    pub fn recall_previous(&mut self) {
        self.completion = None;
        self.search = None;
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
        self.search = None;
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
        self.search = None;
        if self.composer.move_up() {
            self.history.reset_navigation();
        } else {
            self.recall_previous();
        }
    }

    pub fn move_down(&mut self) {
        self.completion = None;
        self.search = None;
        if self.composer.move_down() {
            self.history.reset_navigation();
        } else {
            self.recall_next();
        }
    }

    pub fn tab(&mut self, syntax: &InputSyntax, limit: usize) {
        self.search = None;
        if self.composer.is_empty() {
            self.completion = None;
            self.preview_suppressed = None;
            self.recall_previous();
            return;
        }
        if self.completion.is_some() {
            self.complete(syntax, limit);
            return;
        }
        if self.history.is_navigating() {
            self.recall_previous();
            return;
        }
        self.preview_suppressed = None;
        self.complete(syntax, limit);
    }

    pub fn tab_previous(&mut self, syntax: &InputSyntax, limit: usize) {
        self.search = None;
        if self.composer.is_empty() || self.history.is_navigating() {
            self.completion = None;
            self.preview_suppressed = None;
            return;
        }
        self.preview_suppressed = None;
        self.complete_previous(syntax, limit);
    }

    pub fn refresh_preview(
        &mut self,
        syntax: &InputSyntax,
        preview: CompletionPreviewConfig,
        limit: usize,
        enabled: bool,
    ) {
        if !enabled
            || (!preview.ghost && !preview.carousel)
            || self.history.is_navigating()
            || self.search.is_some()
        {
            self.completion = None;
            return;
        }
        let text = self.composer.text();
        let cursor = self.composer.cursor();
        let token_range = syntax.token_range(text, cursor);
        let Some(key) = preview_suppression_key(syntax, text, cursor) else {
            self.completion = None;
            self.preview_suppressed = None;
            return;
        };
        if self.preview_suppressed.as_deref() == Some(key.as_str()) {
            self.completion = None;
            return;
        }
        self.preview_suppressed = None;
        let graphemes = token_range
            .as_ref()
            .map(|range| text[range.clone()].graphemes(true).count())
            .unwrap_or(0);
        let ghost_chars = if is_nth_word(
            syntax,
            text,
            cursor,
            token_range.as_ref().map(|range| range.start),
        ) {
            preview.ghost_nth_word_chars
        } else {
            preview.ghost_first_word_chars
        };
        let show_ghost = preview.ghost && graphemes >= ghost_chars;
        let show_carousel = preview.carousel && graphemes >= preview.carousel_chars;
        if !show_ghost && !show_carousel {
            self.completion = None;
            return;
        }
        if self.completion.is_some() {
            return;
        }
        self.completion = self.active_completion(syntax, limit);
        if let Some(completion) = self.completion.as_mut() {
            completion.set_auto_preview(show_ghost, show_carousel);
        }
    }

    fn complete(&mut self, syntax: &InputSyntax, limit: usize) {
        if let Some(completion) = self.completion.as_mut() {
            // The first Tab accepts the candidate already presented by auto-preview
            // without changing which preview surfaces are visible. Subsequent Tab
            // presses are explicit cycling, which reveals the carousel.
            if completion.started() {
                completion.show_all_preview();
            }
            let (range, candidate) = completion.select_next();
            self.composer.replace_range(range, &candidate);
            return;
        }

        let Some(mut completion) = self.active_completion(syntax, limit) else {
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

    fn complete_previous(&mut self, syntax: &InputSyntax, limit: usize) {
        if self.completion.is_none() {
            self.completion = self.active_completion(syntax, limit);
        }
        let Some(completion) = self.completion.as_mut() else {
            return;
        };
        completion.show_all_preview();
        let (range, candidate) = completion.select_previous();
        self.composer.replace_range(range, &candidate);
    }

    fn active_completion(&self, syntax: &InputSyntax, limit: usize) -> Option<Completion> {
        let text = self.composer.text();
        let cursor = self.composer.cursor();
        let candidates = self.completer.complete(CompletionRequest {
            text,
            cursor,
            syntax,
            limit,
            hints: &self.hints,
        });
        let _ = candidates.first()?;
        Completion::new(candidates, text)
    }

    pub fn start_history_search(&mut self) {
        if self.composer.is_sensitive() {
            return;
        }
        self.completion = None;
        self.preview_suppressed = None;
        self.history.reset_navigation();
        self.search = Some(HistorySearch::begin(&self.history));
    }

    /// Move to the next older match while reverse search is active.
    pub fn search_next(&mut self) {
        if let Some(search) = self.search.as_mut() {
            search.older(&self.history);
        }
    }

    pub fn search_push(&mut self, ch: char) {
        if let Some(search) = self.search.as_mut() {
            search.push(ch, &self.history);
        }
    }

    pub fn search_backspace(&mut self) {
        if let Some(search) = self.search.as_mut() {
            search.backspace(&self.history);
        }
    }

    /// Put the displayed match into the composer and end search.
    pub fn accept_history_search(&mut self) {
        let Some(search) = self.search.take() else {
            return;
        };
        if let Some(entry) = search.displayed_entry(&self.history).map(str::to_owned) {
            self.completion = None;
            self.history.reset_navigation();
            self.composer.set_text(&entry);
            self.history_recalled = true;
        }
    }

    /// Leave search with the composer draft untouched.
    pub fn cancel_history_search(&mut self) {
        self.search = None;
    }

    pub fn cancel_completion(&mut self, syntax: &InputSyntax) -> bool {
        let Some(completion) = self.completion.take() else {
            return false;
        };
        let (range, original) = completion.cancel();
        self.composer.replace_range(range, &original);
        let text = self.composer.text();
        let cursor = self.composer.cursor();
        self.preview_suppressed = preview_suppression_key(syntax, text, cursor);
        true
    }

    pub fn clear_preview_suppression(&mut self) {
        self.preview_suppressed = None;
    }
}

fn is_nth_word(syntax: &InputSyntax, text: &str, cursor: usize, word_start: Option<usize>) -> bool {
    let Some(fragment) = syntax.raw_fragment_range(text, cursor) else {
        return false;
    };
    let prefix_end = word_start.unwrap_or(cursor);
    let Some(prefix) = text.get(fragment.start..prefix_end) else {
        return false;
    };
    syntax.words(prefix).next().is_some()
}

fn preview_suppression_key(syntax: &InputSyntax, text: &str, cursor: usize) -> Option<String> {
    if let Some(range) = syntax.token_range(text, cursor) {
        return Some(text[range].to_lowercase());
    }
    if cursor == text.len() && text.chars().next_back().is_some_and(char::is_whitespace) {
        return Some(format!("\0trailing-space:{}", text.to_lowercase()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syntax() -> InputSyntax {
        InputSyntax::new(';')
    }

    fn preview_config(first: usize, nth: usize, carousel: usize) -> CompletionPreviewConfig {
        CompletionPreviewConfig {
            ghost: true,
            ghost_first_word_chars: first,
            ghost_nth_word_chars: nth,
            carousel: true,
            carousel_chars: carousel,
        }
    }

    #[test]
    fn tab_on_empty_line_uses_history_only() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look", &syntax);
        input.record_history("loot", &syntax);

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "loot");
        assert!(input.completion.is_none());
        input.tab(&syntax, 8);
        assert_eq!(input.text(), "look");
        assert!(input.completion.is_none());
    }

    #[test]
    fn tab_on_nonempty_line_never_falls_back_to_history() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look", &syntax);
        input.set_text("zzz");

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "zzz");
        assert!(input.completion.is_none());
    }

    #[test]
    fn empty_line_clears_stale_completion_and_uses_history() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look", &syntax);
        input.set_text("lo");
        input.tab(&syntax, 8);
        assert!(input.completion.is_some());

        input.clear();
        input.tab(&syntax, 8);
        assert!(input.completion.is_none());
        assert_eq!(input.text(), "look");
    }

    #[test]
    fn whitespace_only_line_does_not_complete() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look", &syntax);
        input.set_text(" ");

        input.tab(&syntax, 8);
        assert_eq!(input.text(), " ");
        assert!(input.completion.is_none());
    }

    #[test]
    fn preview_respects_first_word_threshold_and_requires_candidates() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("north", &syntax);

        input.set_text("n");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        assert!(input.completion.is_none());

        input.set_text("no");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        assert!(input.completion.is_some());

        input.reset_transient();
        input.set_text("zzz");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        assert!(input.completion.is_none());
    }

    #[test]
    fn first_word_threshold_zero_matches_one_without_empty_queries() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("north", &syntax);

        for threshold in [0, 1] {
            let config = preview_config(threshold, 1, 5);
            input.reset_transient();
            input.clear();
            input.refresh_preview(&syntax, config, 8, true);
            assert!(input.completion().is_none());

            input.set_text(" ");
            input.refresh_preview(&syntax, config, 8, true);
            assert!(input.completion().is_none());

            input.set_text("n");
            input.refresh_preview(&syntax, config, 8, true);
            assert!(input.completion().is_some());
        }
    }

    #[test]
    fn nth_word_threshold_controls_trailing_space_and_typed_words() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("tell samwise do", &syntax);

        input.set_text("tell ");
        input.refresh_preview(&syntax, preview_config(2, 1, 5), 8, true);
        assert!(input.completion().is_none());

        input.refresh_preview(&syntax, preview_config(2, 0, 5), 8, true);
        assert_eq!(
            input.render("> ", 30).lines,
            ["> tell \x1b[2msamwise\x1b[0m"]
        );

        input.reset_transient();
        input.set_text("tell samwise d");
        input.refresh_preview(&syntax, preview_config(2, 1, 5), 8, true);
        assert_eq!(
            input.render("> ", 30).lines,
            ["> tell samwise d\x1b[2mo\x1b[0m"]
        );
    }

    #[test]
    fn first_word_threshold_applies_per_compound_fragment() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look", &syntax);

        input.set_text("tell x;l");
        input.refresh_preview(&syntax, preview_config(2, 1, 5), 8, true);
        assert!(input.completion().is_none());

        input.set_text("tell x;lo");
        input.refresh_preview(&syntax, preview_config(2, 1, 5), 8, true);
        assert!(input.completion().is_some());
    }

    #[test]
    fn trailing_space_ghost_suggests_next_word_from_sequence() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("tell samwise do", &syntax);
        input.set_text("tell samwise ");
        input.refresh_preview(&syntax, preview_config(2, 0, 5), 8, true);

        assert_eq!(input.text(), "tell samwise ");
        let view = input.render("> ", 30);
        assert_eq!(view.lines, ["> tell samwise \x1b[2mdo\x1b[0m"]);

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "tell samwise do");
    }

    #[test]
    fn trailing_space_chains_next_words_from_sequence() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("tell samwise do you", &syntax);

        input.set_text("tell samwise ");
        input.tab(&syntax, 8);
        assert_eq!(input.text(), "tell samwise do");

        input.reset_transient();
        input.set_text("tell samwise do ");
        input.tab(&syntax, 8);
        assert_eq!(input.text(), "tell samwise do you");
    }

    #[test]
    fn trailing_space_does_not_repeat_last_word_after_partial_sequence_prefix() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("play Aelfric", &syntax);
        input.set_text("play Aelfric ");
        input.refresh_preview(&syntax, preview_config(2, 0, 5), 8, true);

        assert!(input.completion().is_none());
        assert_eq!(input.render("> ", 40).lines, ["> play Aelfric "]);
    }

    #[test]
    fn trailing_space_has_no_word_store_fallback() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look north", &syntax);
        input.set_text("zzz ");
        input.refresh_preview(&syntax, preview_config(2, 0, 5), 8, true);
        assert!(input.completion().is_none());

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "zzz ");
    }

    #[test]
    fn trailing_space_skips_fragments_longer_than_sequence_window() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("tell samwise do you want to xp", &syntax);
        input.set_text("tell samwise do you want ");
        input.refresh_preview(&syntax, preview_config(2, 0, 5), 8, true);
        assert!(input.completion().is_none());

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "tell samwise do you want ");
    }

    #[test]
    fn trailing_space_ghost_accepts_without_carousel_until_cycling() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("k smuggler", &syntax);
        input.record_history("k south", &syntax);
        input.set_text("k ");
        input.refresh_preview(&syntax, preview_config(2, 0, 5), 8, true);

        let view = input.render("> ", 20);
        assert_eq!(view.lines, ["> k \x1b[2msouth\x1b[0m"]);
        assert!(!input.completion().unwrap().carousel_visible());

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "k south");
        assert!(!input.completion().unwrap().carousel_visible());

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "k smuggler");
        assert!(input.completion().unwrap().carousel_visible());
    }

    #[test]
    fn trailing_space_escape_suppresses_next_word_until_text_changes() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("tell samwise do", &syntax);
        let config = preview_config(2, 0, 5);
        input.set_text("tell samwise ");
        input.refresh_preview(&syntax, config, 8, true);
        assert!(input.completion().is_some());

        assert!(input.cancel_completion(&syntax));
        assert_eq!(input.text(), "tell samwise ");
        input.refresh_preview(&syntax, config, 8, true);
        assert!(input.completion().is_none());

        input.set_text("tell samwise d");
        input.refresh_preview(&syntax, config, 8, true);
        assert!(input.completion().is_some());
    }

    #[test]
    fn preview_is_suppressed_until_the_token_changes() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("north", &syntax);
        input.set_text("nort");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        assert!(input.cancel_completion(&syntax));

        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        assert!(input.completion.is_none());

        input.set_text("nortx");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        assert!(input.completion.is_none());

        input.set_text("nort");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        assert!(input.completion.is_some());
    }

    #[test]
    fn preview_is_disabled_when_completion_is_off() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("north", &syntax);
        input.set_text("nort");

        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, false);
        assert!(input.completion.is_none());
    }

    #[test]
    fn tab_accepts_a_preview_without_prior_insertion() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("north", &syntax);
        input.set_text("nort");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        assert_eq!(input.text(), "nort");

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "north");
    }

    #[test]
    fn ghost_preview_renders_at_end_and_hides_when_unavailable() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("your", &syntax);
        input.set_text("you");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);

        let view = input.render("> ", 20);
        assert_eq!(view.lines, ["> you\x1b[2mr\x1b[0m"]);
        assert_eq!(view.cursor.col, 5);

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "your");
        let view = input.render("> ", 20);
        assert_eq!(view.lines, ["> your"]);

        input.reset_transient();
        input.set_text("you");
        input.edit(|composer| composer.select_all());
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        let view = input.render("> ", 20);
        assert!(!view.lines.iter().any(|line| line.contains("\x1b[2m")));

        input.reset_transient();
        input.set_text("you");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        input.start_history_search();
        let view = input.render("> ", 20);
        assert!(!view.lines.iter().any(|line| line.contains("\x1b[2m")));
    }

    #[test]
    fn ghost_preview_wraps_rows_without_moving_cursor() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("yourlongword", &syntax);
        input.set_text("you");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);

        let view = input.render("> ", 6);
        assert_eq!(
            view.lines,
            [
                "> you\x1b[2mr\x1b[0m",
                "\x1b[2mlongwo\x1b[0m",
                "\x1b[2mrd\x1b[0m"
            ]
        );
        assert_eq!(view.cursor.row, 0);
        assert_eq!(view.cursor.col, 5);
    }

    #[test]
    fn ghost_and_carousel_thresholds_are_independent() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("northern", &syntax);
        input.set_text("nort");
        input.refresh_preview(&syntax, preview_config(2, 1, 5), 8, true);
        assert!(input.completion().is_some());
        assert!(!input.completion().unwrap().carousel_visible());
        let view = input.render("> ", 20);
        assert_eq!(view.lines, ["> nort\x1b[2mhern\x1b[0m"]);
        assert_eq!(view.cursor.col, 6);

        input.reset_transient();
        input.set_text("no");
        input.refresh_preview(
            &syntax,
            CompletionPreviewConfig {
                ghost: false,
                carousel: true,
                ..preview_config(2, 1, 1)
            },
            8,
            true,
        );
        assert!(input.completion().unwrap().carousel_visible());
        let view = input.render("> ", 20);
        assert_eq!(view.lines, ["> no"]);

        input.reset_transient();
        input.set_text("nort");
        input.refresh_preview(
            &syntax,
            CompletionPreviewConfig {
                ghost: false,
                carousel: false,
                ..preview_config(2, 1, 5)
            },
            8,
            true,
        );
        assert!(input.completion().is_none());

        input.reset_transient();
        input.set_text("nort");
        input.refresh_preview(
            &syntax,
            CompletionPreviewConfig {
                ghost: true,
                carousel: false,
                ..preview_config(2, 1, 5)
            },
            8,
            true,
        );
        assert!(!input.completion().unwrap().carousel_visible());
        assert_eq!(input.render("> ", 20).lines, ["> nort\x1b[2mhern\x1b[0m"]);

        input.reset_transient();
        input.set_text("nort");
        input.refresh_preview(&syntax, preview_config(2, 1, 5), 8, true);
        input.tab(&syntax, 8);
        assert_eq!(input.text(), "northern");
        assert!(!input.completion().unwrap().carousel_visible());

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "northern");
        assert!(input.completion().unwrap().carousel_visible());
    }

    #[test]
    fn accepting_ghost_preview_keeps_carousel_hidden_until_cycling() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("northern", &syntax);
        input.record_history("northward", &syntax);
        input.set_text("nort");
        input.refresh_preview(&syntax, preview_config(2, 1, 5), 8, true);
        assert!(!input.completion().unwrap().carousel_visible());

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "northward");
        assert!(!input.completion().unwrap().carousel_visible());

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "northern");
        assert!(input.completion().unwrap().carousel_visible());
    }

    #[test]
    fn tab_extends_common_prefix_then_cycles_and_cancels() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("hello", &syntax);
        input.record_history("help", &syntax);
        input.set_text("he");

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "hel");
        assert!(input.completion.is_some());

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "help");
        input.tab(&syntax, 8);
        assert_eq!(input.text(), "hello");

        assert!(input.cancel_completion(&syntax));
        assert_eq!(input.text(), "he");
        assert!(input.completion.is_none());
    }

    #[test]
    fn shift_tab_cycles_backwards_and_wraps() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("hello", &syntax);
        input.record_history("help", &syntax);
        input.set_text("he");

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "hel");
        assert!(input.completion.is_some());

        input.tab_previous(&syntax, 8);
        assert_eq!(input.text(), "hello");
        assert!(input.completion().unwrap().carousel_visible());

        input.tab_previous(&syntax, 8);
        assert_eq!(input.text(), "help");

        input.tab_previous(&syntax, 8);
        assert_eq!(input.text(), "hello");

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "help");
    }

    #[test]
    fn shift_tab_from_preview_selects_last_candidate_and_reveals_carousel() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("northern", &syntax);
        input.record_history("northward", &syntax);
        input.set_text("nort");
        input.refresh_preview(&syntax, preview_config(2, 1, 5), 8, true);
        assert!(!input.completion().unwrap().carousel_visible());

        input.tab_previous(&syntax, 8);
        assert_eq!(input.text(), "northern");
        assert!(input.completion().unwrap().carousel_visible());
    }

    #[test]
    fn shift_tab_on_empty_line_does_not_recall_history() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look", &syntax);

        input.tab_previous(&syntax, 8);
        assert_eq!(input.text(), "");
        assert!(input.completion.is_none());
    }

    #[test]
    fn history_tab_marks_recalled_history_and_replacement_resets_navigation() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look", &syntax);

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "look");
        assert!(input.take_recalled_history());
        assert!(!input.take_recalled_history());

        input.replace_history(
            vec!["north".to_owned(), "south".to_owned()],
            &syntax,
            std::iter::empty(),
        );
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
        let syntax = syntax();
        input.record_history("look", &syntax);
        input.tab(&syntax, 8);
        assert_eq!(input.text(), "look");

        input.replace_history(Vec::new(), &syntax, std::iter::empty());
        assert!(input.history.is_empty());
        assert!(!input.is_history_navigating());
        let text = input.text().to_owned();
        assert_eq!(input.history.previous_entry(&text), None);
    }

    #[test]
    fn history_replacement_preserves_active_navigation_when_entry_remains() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("one", &syntax);
        input.record_history("two", &syntax);
        input.tab(&syntax, 8);
        assert_eq!(input.text(), "two");
        assert!(input.is_history_navigating());

        input.replace_history(
            ["zero", "one", "two"].map(str::to_owned),
            &syntax,
            std::iter::empty(),
        );
        assert!(input.is_history_navigating());

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "one");
    }

    #[test]
    fn history_replacement_preserves_duplicate_navigation_position() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look", &syntax);
        input.record_history("north", &syntax);
        input.record_history("look", &syntax);
        input.recall_previous();
        input.recall_previous();
        input.recall_previous();
        assert_eq!(input.text(), "look");

        input.replace_history(
            ["old", "look", "north", "look"].map(str::to_owned),
            &syntax,
            std::iter::empty(),
        );

        input.tab(&syntax, 8);
        assert_eq!(input.text(), "old");
    }

    #[test]
    fn history_replacement_preserves_draft_recall_provenance() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look", &syntax);
        input.recall_previous();
        input.replace_history(["north".to_owned()], &syntax, std::iter::empty());
        input.recall_previous();
        input.replace_history(
            ["old".to_owned(), "north".to_owned()],
            &syntax,
            std::iter::empty(),
        );

        input.recall_next();
        assert_eq!(input.text(), "look");
        assert!(input.take_recalled_history());
    }

    #[test]
    fn history_replacement_preserves_pending_recall_provenance() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look", &syntax);
        input.recall_previous();
        assert!(input.history_recalled);

        input.replace_history(["north".to_owned()], &syntax, std::iter::empty());
        assert!(input.take_recalled_history());
        assert!(!input.is_history_navigating());
    }

    #[test]
    fn replace_history_rebuilds_completion_and_seeds_explicit_words() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look", &syntax);
        input.replace_history(["north".to_owned()], &syntax, ["local"]);

        input.set_text("loo");
        input.tab(&syntax, 8);
        assert_eq!(input.text(), "loo");
        assert!(input.completion.is_none());

        input.set_text("lo");
        input.tab(&syntax, 8);
        assert_eq!(input.text(), "local");
    }

    #[test]
    fn history_collapses_consecutive_duplicates_from_load_and_local_input() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.replace_history(
            ["north", "north", "south"].map(str::to_owned),
            &syntax,
            std::iter::empty(),
        );
        input.record_history("south", &syntax);
        input.record_history("south", &syntax);
        input.record_history("north", &syntax);

        assert_eq!(
            input.history_entries().collect::<Vec<_>>(),
            ["north", "south", "north"]
        );
    }

    fn displayed(input: &InputModel) -> Option<&str> {
        input
            .search
            .as_ref()
            .and_then(|search| search.displayed_entry(&input.history))
    }

    #[test]
    fn reverse_search_narrows_cycles_and_accepts() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look north", &syntax);
        input.record_history("score", &syntax);
        input.record_history("look south", &syntax);
        input.set_text("draft");

        input.start_history_search();
        assert!(input.is_history_searching());
        assert_eq!(input.history_search_query(), Some(""));
        assert!(!input.history_search_failed());
        assert_eq!(displayed(&input), Some("look south"));
        assert_eq!(input.text(), "draft");

        for ch in "LOO".chars() {
            input.search_push(ch);
        }
        assert_eq!(input.history_search_query(), Some("LOO"));
        assert_eq!(displayed(&input), Some("look south"));
        assert_eq!(input.search.as_ref().unwrap().highlight(), Some(0..3));
        let rendered = input.render("", 80);
        assert!(rendered.lines[0].contains("\x1b[7mloo\x1b[27mk south"));

        input.search_next();
        assert_eq!(displayed(&input), Some("look north"));
        input.search_next();
        assert_eq!(displayed(&input), Some("look north"));

        input.accept_history_search();
        assert!(!input.is_history_searching());
        assert_eq!(input.text(), "look north");
        assert!(input.take_recalled_history());
    }

    #[test]
    fn reverse_search_cancel_and_failed_query_preserve_draft_and_last_match() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("alpha", &syntax);
        input.set_text("draft");

        input.start_history_search();
        input.search_push('z');
        assert!(input.history_search_failed());
        assert_eq!(displayed(&input), Some("alpha"));
        assert_eq!(input.search.as_ref().unwrap().highlight(), None);

        input.cancel_history_search();
        assert!(!input.is_history_searching());
        assert_eq!(input.text(), "draft");
        assert!(!input.take_recalled_history());
    }

    #[test]
    fn reverse_search_backspace_and_paste_edit_query_only() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.record_history("look north", &syntax);
        input.record_history("look south", &syntax);

        input.start_history_search();
        input.paste("L\nook n\t");
        assert_eq!(input.history_search_query(), Some("Look n"));
        assert_eq!(displayed(&input), Some("look north"));
        assert_eq!(input.text(), "");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        assert!(input.completion.is_none());

        input.search_backspace();
        assert_eq!(input.history_search_query(), Some("Look "));
        assert_eq!(displayed(&input), Some("look south"));

        input.edit(|composer| composer.insert_char('x'));
        assert!(!input.is_history_searching());
        assert_eq!(input.text(), "x");
    }

    #[test]
    fn reverse_search_with_empty_history_stays_failed() {
        let mut input = InputModel::new();
        input.set_text("draft");
        input.start_history_search();
        assert!(input.history_search_failed());
        assert_eq!(displayed(&input), None);
        input.accept_history_search();
        assert!(!input.is_history_searching());
        assert_eq!(input.text(), "draft");
    }

    #[test]
    fn replace_hints_noops_on_equal_snapshot_and_clears_on_change() {
        let mut input = InputModel::new();
        let syntax = syntax();
        let hints = vec![CompletionHint {
            text: "hiddensla".to_owned(),
            scope: crate::CompletionScope::Commands(vec!["open".to_owned()]),
        }];
        input.set_text("open h");
        input.replace_hints(hints.clone());
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        assert!(input.completion().is_some());
        input.tab(&syntax, 8);
        assert!(input.completion().is_some());
        assert!(input.completion().unwrap().started());

        input.replace_hints(hints);
        assert!(input.completion().is_some());

        input.replace_hints(Vec::new());
        assert!(input.completion().is_none());
        assert!(input.hints.is_empty());
    }

    #[test]
    fn reload_completion_preserves_hints_and_reset_session_clears_them() {
        let mut input = InputModel::new();
        let syntax = syntax();
        input.replace_hints(vec![CompletionHint {
            text: "hiddensla".to_owned(),
            scope: crate::CompletionScope::Any,
        }]);
        input.reload_completion(&syntax, Vec::<&str>::new());
        input.set_text("hi");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        assert!(input.completion().is_some());

        input.reset_session();
        input.set_text("hi");
        input.refresh_preview(&syntax, CompletionPreviewConfig::default(), 8, true);
        assert!(input.completion().is_none());
        assert!(input.hints.is_empty());
    }
}
