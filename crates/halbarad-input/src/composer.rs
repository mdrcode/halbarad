use std::collections::VecDeque;
use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroize;

use halbarad_text::{display_width, truncate_to_width, wrap_to_width};

/// Cursor position relative to a rendered live region.
///
/// `row` is zero-based within the wrapped region; `col` is a display-cell
/// offset from the start of that row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveCursor {
    pub row: u16,
    pub col: u16,
}

const UNDO_LIMIT: usize = 100;
const REVERSE_ON: &str = "\x1b[7m";
const REVERSE_OFF: &str = "\x1b[27m";

/// Editable composer state with a byte cursor at grapheme boundaries.
#[derive(Debug, Default)]
pub struct Composer {
    text: String,
    cursor: usize,
    selection_anchor: Option<usize>,
    undo: VecDeque<Snapshot>,
    redo: VecDeque<Snapshot>,
    sensitive: bool,
}

#[derive(Debug, Clone)]
struct Snapshot {
    text: String,
    cursor: usize,
    selection_anchor: Option<usize>,
}

/// Rendered composer lines and the cursor position relative to those lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerView {
    pub lines: Vec<String>,
    pub cursor: LiveCursor,
}

impl Composer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn selection_range(&self) -> Option<Range<usize>> {
        let anchor = self.selection_anchor?;
        (anchor != self.cursor).then(|| anchor.min(self.cursor)..anchor.max(self.cursor))
    }

    pub fn select_all(&mut self) {
        self.selection_anchor = Some(0);
        self.cursor = self.text.len();
    }

    pub fn clear_selection(&mut self) {
        self.selection_anchor = None;
    }

    /// Enter or leave sensitive input mode. Entering clears the buffer and edit
    /// history so secrets are not kept in undo snapshots.
    pub fn set_sensitive(&mut self, sensitive: bool) {
        self.sensitive = sensitive;
        self.text.zeroize();
        self.cursor = 0;
        self.selection_anchor = None;
        self.undo.clear();
        self.redo.clear();
    }

    pub fn is_sensitive(&self) -> bool {
        self.sensitive
    }

    pub fn insert_char(&mut self, ch: char) {
        self.checkpoint();
        self.erase_selection();
        self.text.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }

    pub fn insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.checkpoint();
        self.erase_selection();
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    /// Insert pasted text, preserving line breaks. Carriage returns are
    /// normalized to newlines, tabs become spaces, and other controls are
    /// dropped.
    pub fn insert_paste(&mut self, text: &str) {
        let mut normalized = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();

        while let Some(ch) = chars.next() {
            match ch {
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    normalized.push('\n');
                }
                '\n' => normalized.push('\n'),
                '\t' => normalized.push(' '),
                ch if ch.is_control() => {}
                ch => normalized.push(ch),
            }
        }

        self.insert_str(&normalized);
    }

    pub fn backspace(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let Some(previous) = self.previous_boundary(self.cursor) else {
            return false;
        };
        self.checkpoint();
        self.text.drain(previous..self.cursor);
        self.cursor = previous;
        true
    }

    pub fn delete(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let Some(next) = self.next_boundary(self.cursor) else {
            return false;
        };
        self.checkpoint();
        self.text.drain(self.cursor..next);
        true
    }

    pub fn move_left(&mut self) -> bool {
        self.clear_selection();
        self.move_left_inner()
    }

    pub fn move_left_selecting(&mut self) -> bool {
        self.begin_selection();
        self.move_left_inner()
    }

    fn move_left_inner(&mut self) -> bool {
        let Some(previous) = self.previous_boundary(self.cursor) else {
            return false;
        };
        self.cursor = previous;
        true
    }

    pub fn move_right(&mut self) -> bool {
        self.clear_selection();
        self.move_right_inner()
    }

    pub fn move_right_selecting(&mut self) -> bool {
        self.begin_selection();
        self.move_right_inner()
    }

    fn move_right_inner(&mut self) -> bool {
        let Some(next) = self.next_boundary(self.cursor) else {
            return false;
        };
        self.cursor = next;
        true
    }

    pub fn move_home(&mut self) {
        self.clear_selection();
        self.cursor = self.line_start(self.cursor);
    }

    pub fn move_home_selecting(&mut self) {
        self.begin_selection();
        self.cursor = self.line_start(self.cursor);
    }

    pub fn move_end(&mut self) {
        self.clear_selection();
        self.cursor = self.line_end(self.cursor);
    }

    pub fn move_end_selecting(&mut self) {
        self.begin_selection();
        self.cursor = self.line_end(self.cursor);
    }

    pub fn move_up(&mut self) -> bool {
        self.clear_selection();
        self.move_line(-1)
    }

    pub fn move_up_selecting(&mut self) -> bool {
        self.begin_selection();
        self.move_line(-1)
    }

    pub fn move_down(&mut self) -> bool {
        self.clear_selection();
        self.move_line(1)
    }

    pub fn move_down_selecting(&mut self) -> bool {
        self.begin_selection();
        self.move_line(1)
    }

    pub fn move_word_left(&mut self) {
        self.clear_selection();
        self.cursor = self.word_left_target();
    }

    pub fn move_word_left_selecting(&mut self) {
        self.begin_selection();
        self.cursor = self.word_left_target();
    }

    pub fn move_word_right(&mut self) {
        self.clear_selection();
        self.cursor = self.word_right_target();
    }

    pub fn move_word_right_selecting(&mut self) {
        self.begin_selection();
        self.cursor = self.word_right_target();
    }

    pub fn delete_word_left(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let start = self.word_left_target();
        if start == self.cursor {
            return false;
        }
        self.checkpoint();
        self.text.drain(start..self.cursor);
        self.cursor = start;
        true
    }

    pub fn delete_word_right(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let end = self.word_right_target();
        if end == self.cursor {
            return false;
        }
        self.checkpoint();
        self.text.drain(self.cursor..end);
        true
    }

    pub fn delete_to_start(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let start = self.line_start(self.cursor);
        if start == self.cursor {
            return false;
        }
        self.checkpoint();
        self.text.drain(start..self.cursor);
        self.cursor = start;
        true
    }

    pub fn delete_to_end(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        let end = self.line_end(self.cursor);
        if end == self.cursor {
            return false;
        }
        self.checkpoint();
        self.text.drain(self.cursor..end);
        true
    }

    pub fn clear(&mut self) {
        if self.text.is_empty() {
            self.selection_anchor = None;
            return;
        }
        self.checkpoint();
        self.text.zeroize();
        self.cursor = 0;
        self.selection_anchor = None;
    }

    /// Replace a byte range, placing the cursor after the replacement.
    pub fn replace_range(&mut self, range: Range<usize>, text: &str) -> bool {
        if range.start > range.end
            || range.end > self.text.len()
            || !self.text.is_char_boundary(range.start)
            || !self.text.is_char_boundary(range.end)
        {
            return false;
        }
        if &self.text[range.clone()] == text {
            self.cursor = range.start + text.len();
            self.selection_anchor = None;
            return true;
        }
        self.checkpoint();
        self.text.replace_range(range.clone(), text);
        self.cursor = range.start + text.len();
        self.selection_anchor = None;
        true
    }

    pub fn set_text(&mut self, text: &str) {
        if self.text == text {
            self.cursor = text.len();
            self.selection_anchor = None;
            return;
        }
        self.checkpoint();
        self.text.zeroize();
        self.text.push_str(text);
        self.cursor = self.text.len();
        self.selection_anchor = None;
    }

    pub fn take(&mut self) -> String {
        self.cursor = 0;
        self.selection_anchor = None;
        self.undo.clear();
        self.redo.clear();
        std::mem::take(&mut self.text)
    }

    pub fn undo(&mut self) -> bool {
        if self.sensitive {
            return false;
        }
        let Some(previous) = self.undo.pop_back() else {
            return false;
        };
        self.redo.push_back(self.snapshot());
        self.restore(previous);
        true
    }

    pub fn redo(&mut self) -> bool {
        if self.sensitive {
            return false;
        }
        let Some(next) = self.redo.pop_back() else {
            return false;
        };
        self.undo.push_back(self.snapshot());
        self.trim_undo();
        self.restore(next);
        true
    }

    fn checkpoint(&mut self) {
        if self.sensitive {
            self.undo.clear();
            self.redo.clear();
            return;
        }
        self.undo.push_back(self.snapshot());
        self.trim_undo();
        self.redo.clear();
    }

    fn trim_undo(&mut self) {
        while self.undo.len() > UNDO_LIMIT {
            self.undo.pop_front();
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            cursor: self.cursor,
            selection_anchor: self.selection_anchor,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.cursor = snapshot.cursor;
        self.selection_anchor = snapshot.selection_anchor;
    }

    fn begin_selection(&mut self) {
        if self.selection_anchor.is_none() {
            self.selection_anchor = Some(self.cursor);
        }
    }

    fn erase_selection(&mut self) -> bool {
        let Some(range) = self.selection_range() else {
            return false;
        };
        self.text.drain(range.clone());
        self.cursor = range.start;
        self.selection_anchor = None;
        true
    }

    fn delete_selection(&mut self) -> bool {
        if self.selection_range().is_none() {
            return false;
        }
        self.checkpoint();
        self.erase_selection()
    }

    fn line_start(&self, cursor: usize) -> usize {
        self.text[..cursor]
            .rfind('\n')
            .map(|index| index + 1)
            .unwrap_or(0)
    }

    fn line_end(&self, cursor: usize) -> usize {
        self.text[cursor..]
            .find('\n')
            .map(|index| cursor + index)
            .unwrap_or(self.text.len())
    }

    fn move_line(&mut self, delta: isize) -> bool {
        let start = self.line_start(self.cursor);
        let end = self.line_end(self.cursor);
        let column = self.text[start..self.cursor].graphemes(true).count();

        let (target_start, target_end) = if delta < 0 {
            if start == 0 {
                return false;
            }
            let previous_end = start - 1;
            let previous_start = self.text[..previous_end]
                .rfind('\n')
                .map(|index| index + 1)
                .unwrap_or(0);
            (previous_start, previous_end)
        } else {
            if end >= self.text.len() {
                return false;
            }
            let next_start = end + 1;
            let next_end = self.text[next_start..]
                .find('\n')
                .map(|index| next_start + index)
                .unwrap_or(self.text.len());
            (next_start, next_end)
        };

        self.cursor = self.text[target_start..target_end]
            .grapheme_indices(true)
            .nth(column)
            .map(|(index, _)| target_start + index)
            .unwrap_or(target_end);
        true
    }

    /// Render the input leader and composer text, returning wrapped lines and
    /// the cursor relative to those lines.
    pub fn render(&self, leader: &str, width: usize) -> ComposerView {
        Self::render_text(
            leader,
            width,
            &self.text,
            self.cursor,
            self.selection_range(),
        )
    }

    pub(crate) fn render_with_ghost(
        &self,
        leader: &str,
        width: usize,
        ghost: Option<&str>,
    ) -> ComposerView {
        let mut view = self.render(leader, width);
        if let Some(ghost) = ghost {
            append_ghost(&mut view.lines, width, ghost);
        }
        view
    }

    /// Render a masked version without exposing the underlying text.
    pub fn render_masked(&self, leader: &str, width: usize, mask: char) -> ComposerView {
        let visible = self
            .text
            .graphemes(true)
            .map(|grapheme| {
                if grapheme == "\n" {
                    "\n".to_owned()
                } else {
                    mask.to_string()
                }
            })
            .collect::<String>();
        let cursor_graphemes = self.text[..self.cursor].graphemes(true).count();
        let cursor = visible
            .grapheme_indices(true)
            .nth(cursor_graphemes)
            .map(|(index, _)| index)
            .unwrap_or(visible.len());
        Self::render_text(leader, width, &visible, cursor, self.selection_range())
    }

    pub(crate) fn render_text(
        leader: &str,
        width: usize,
        text: &str,
        cursor: usize,
        highlight: Option<Range<usize>>,
    ) -> ComposerView {
        let mut lines = Vec::new();
        let mut cursor_row = 0;
        let mut cursor_col = 0;
        let mut line_start = 0;

        for (index, line) in text.split('\n').enumerate() {
            let line_end = line_start + line.len();
            let prefix = if index == 0 { leader } else { "" };
            let display = Self::decorate_line(line, line_start, highlight.as_ref());
            let full = format!("{prefix}{display}");
            let base_row = lines.len();
            let rows = wrap_to_width(&full, width);

            if cursor >= line_start && cursor <= line_end {
                let before = format!("{prefix}{}", &line[..cursor - line_start]);
                let before_rows = wrap_to_width(&before, width);
                let mut row = base_row + before_rows.len().saturating_sub(1);
                let mut col = display_width(before_rows.last().map(String::as_str).unwrap_or(""));
                if width > 0 && col >= width {
                    row += 1;
                    col = 0;
                }
                cursor_row = row;
                cursor_col = col;
            }

            lines.extend(rows);
            line_start = line_end + 1;
        }

        while cursor_row >= lines.len() {
            lines.push(String::new());
        }

        ComposerView {
            lines,
            cursor: LiveCursor {
                row: cursor_row.min(u16::MAX as usize) as u16,
                col: cursor_col.min(u16::MAX as usize) as u16,
            },
        }
    }

    fn decorate_line(line: &str, line_start: usize, highlight: Option<&Range<usize>>) -> String {
        let Some(highlight) = highlight else {
            return line.to_owned();
        };
        let line_end = line_start + line.len();
        let start = highlight.start.max(line_start);
        let end = highlight.end.min(line_end);
        if start >= end {
            return line.to_owned();
        }
        let local_start = start - line_start;
        let local_end = end - line_start;
        format!(
            "{}{}{}{}{}",
            &line[..local_start],
            REVERSE_ON,
            &line[local_start..local_end],
            REVERSE_OFF,
            &line[local_end..]
        )
    }

    fn previous_boundary(&self, index: usize) -> Option<usize> {
        self.text[..index]
            .graphemes(true)
            .next_back()
            .map(|grapheme| index - grapheme.len())
    }
    fn next_boundary(&self, index: usize) -> Option<usize> {
        self.text[index..]
            .graphemes(true)
            .next()
            .map(|grapheme| index + grapheme.len())
    }

    fn word_left_target(&self) -> usize {
        let mut index = self.cursor;

        while let Some(previous) = self.previous_boundary(index) {
            if !grapheme_is_whitespace(&self.text[previous..index]) {
                break;
            }
            index = previous;
        }

        while let Some(previous) = self.previous_boundary(index) {
            if grapheme_is_whitespace(&self.text[previous..index]) {
                break;
            }
            index = previous;
        }

        index
    }

    fn word_right_target(&self) -> usize {
        let mut index = self.cursor;

        while let Some(next) = self.next_boundary(index) {
            if !grapheme_is_whitespace(&self.text[index..next]) {
                break;
            }
            index = next;
        }

        while let Some(next) = self.next_boundary(index) {
            if grapheme_is_whitespace(&self.text[index..next]) {
                break;
            }
            index = next;
        }

        while let Some(next) = self.next_boundary(index) {
            if !grapheme_is_whitespace(&self.text[index..next]) {
                break;
            }
            index = next;
        }

        index
    }
}

fn grapheme_is_whitespace(grapheme: &str) -> bool {
    grapheme.chars().all(char::is_whitespace)
}

const GHOST_STYLE: &str = "\x1b[2m";
const GHOST_STYLE_RESET: &str = "\x1b[0m";

fn append_ghost(lines: &mut Vec<String>, width: usize, ghost: &str) {
    if width == 0 || ghost.is_empty() || ghost.chars().any(char::is_control) {
        return;
    }
    let mut remaining = ghost;
    let last = lines.last_mut().expect("render_text always produces a row");
    let room = width.saturating_sub(display_width(last));
    if room > 0 {
        let chunk = truncate_to_width(remaining, room);
        if !chunk.is_empty() {
            last.push_str(GHOST_STYLE);
            last.push_str(chunk);
            last.push_str(GHOST_STYLE_RESET);
            remaining = &remaining[chunk.len()..];
        }
    }
    for row in wrap_to_width(remaining, width) {
        if !row.is_empty() {
            lines.push(format!("{GHOST_STYLE}{row}{GHOST_STYLE_RESET}"));
        }
    }
}

impl Drop for Composer {
    fn drop(&mut self) {
        self.text.zeroize();
        for snapshot in &mut self.undo {
            snapshot.text.zeroize();
        }
        for snapshot in &mut self.redo {
            snapshot.text.zeroize();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_composer(text: &str, cursor: usize) -> Composer {
        let mut composer = Composer::new();
        composer.insert_str(text);
        composer.cursor = cursor;
        composer
    }

    #[test]
    fn moves_home_and_end() {
        let mut composer = make_composer("abcdef", 3);
        composer.move_home();
        assert_eq!(composer.cursor(), 0);
        composer.move_end();
        assert_eq!(composer.cursor(), 6);
    }

    #[test]
    fn edits_at_cursor() {
        let mut composer = Composer::new();
        composer.insert_str("abc");
        composer.move_left();
        composer.backspace();
        assert_eq!(composer.text(), "ac");
        assert_eq!(composer.cursor(), 1);

        composer.insert_char('X');
        assert_eq!(composer.text(), "aXc");
        composer.move_left();
        composer.delete();
        assert_eq!(composer.text(), "ac");
    }

    #[test]
    fn undo_redo_edits() {
        let mut composer = Composer::new();
        composer.insert_str("abc");
        composer.insert_char('d');

        assert!(composer.undo());
        assert_eq!(composer.text(), "abc");
        assert_eq!(composer.cursor(), 3);

        assert!(composer.undo());
        assert_eq!(composer.text(), "");
        assert!(!composer.undo());

        assert!(composer.redo());
        assert_eq!(composer.text(), "abc");

        composer.insert_char('X');
        assert!(!composer.redo());
        assert_eq!(composer.text(), "abcX");
    }

    #[test]
    fn undo_restores_deletion_and_cursor() {
        let mut composer = make_composer("hello", 5);
        composer.backspace();
        assert_eq!(composer.text(), "hell");
        assert!(composer.undo());
        assert_eq!(composer.text(), "hello");
        assert_eq!(composer.cursor(), 5);
    }

    #[test]
    fn take_clears_edit_history() {
        let mut composer = make_composer("hello", 5);
        assert_eq!(composer.take(), "hello");
        assert!(!composer.undo());
        assert!(!composer.redo());
    }

    #[test]
    fn masks_sensitive_rendering() {
        let mut composer = Composer::new();
        composer.set_sensitive(true);
        composer.insert_str("hunter2");
        let view = composer.render_masked("> ", 20, '*');
        assert_eq!(view.lines, ["> *******"]);
        assert_eq!(view.cursor, LiveCursor { row: 0, col: 9 });
        assert!(!view.lines[0].contains("hunter2"));
    }

    #[test]
    fn sensitive_mode_disables_undo_and_clears_buffer() {
        let mut composer = Composer::new();
        composer.insert_str("visible");
        composer.set_sensitive(true);
        assert!(composer.text().is_empty());
        assert!(!composer.undo());
        composer.insert_str("secret");
        assert!(!composer.undo());
        assert!(!composer.redo());
    }

    #[test]
    fn preserves_line_breaks_in_pasted_text() {
        let mut composer = Composer::new();
        composer.insert_paste("one\r\ntwo\tthree\u{7}four");
        assert_eq!(composer.text(), "one\ntwo threefour");
        assert_eq!(composer.cursor(), composer.text().len());
    }

    #[test]
    fn replaces_byte_ranges_at_the_cursor() {
        let mut composer = make_composer("say he now", 6);
        assert!(composer.replace_range(4..6, "hello"));
        assert_eq!(composer.text(), "say hello now");
        assert_eq!(composer.cursor(), 9);
    }

    #[test]
    fn edits_grapheme_clusters_as_units() {
        let family = "👨‍👩‍👧‍👦";
        let mut composer = make_composer(&format!("a{family}b"), 1 + family.len() + 1);
        composer.move_left();
        assert_eq!(composer.cursor(), 1 + family.len());
        composer.backspace();
        assert_eq!(composer.text(), "ab");
        assert_eq!(composer.cursor(), 1);

        let view = make_composer(family, family.len()).render("> ", 10);
        assert_eq!(view.lines, [format!("> {family}")]);
        assert_eq!(view.cursor, LiveCursor { row: 0, col: 4 });

        let view = make_composer(family, family.len()).render_masked("> ", 10, '*');
        assert_eq!(view.lines, ["> *"]);
        assert_eq!(view.cursor, LiveCursor { row: 0, col: 3 });
    }

    #[test]
    fn edits_unicode_boundaries() {
        let mut composer = make_composer("a界b", 5);
        composer.move_left();
        assert_eq!(composer.cursor(), 4);
        composer.backspace();
        assert_eq!(composer.text(), "ab");
        assert_eq!(composer.cursor(), 1);

        composer.insert_str("界");
        assert_eq!(composer.text(), "a界b");
    }

    #[test]
    fn moves_and_deletes_words() {
        let mut composer = make_composer("hello world", 11);
        composer.delete_word_left();
        assert_eq!(composer.text(), "hello ");
        assert_eq!(composer.cursor(), 6);

        composer.move_home();
        composer.move_word_right();
        assert_eq!(composer.cursor(), 6);

        let mut moved = make_composer("hello world", 11);
        moved.move_word_left();
        assert_eq!(moved.cursor(), 6);

        let mut right = make_composer("hello world", 5);
        assert!(right.delete_word_right());
        assert_eq!(right.text(), "hello");
        assert_eq!(right.cursor(), 5);
    }

    #[test]
    fn deletes_to_boundaries() {
        let mut composer = make_composer("abcdef", 3);
        composer.delete_to_end();
        assert_eq!(composer.text(), "abc");
        composer.delete_to_start();
        assert_eq!(composer.text(), "");
    }

    #[test]
    fn renders_cursor_at_end() {
        let composer = make_composer("abc", 3);
        let view = composer.render("> ", 6);
        assert_eq!(view.lines, ["> abc"]);
        assert_eq!(view.cursor, LiveCursor { row: 0, col: 5 });
    }

    #[test]
    fn renders_wrapped_cursor() {
        let composer = make_composer("abcdef", 6);
        let view = composer.render("> ", 5);
        assert_eq!(view.lines, ["> abc", "def"]);
        assert_eq!(view.cursor, LiveCursor { row: 1, col: 3 });
    }

    #[test]
    fn renders_after_full_width_boundary() {
        let composer = make_composer("abc", 3);
        let view = composer.render("> ", 5);
        assert_eq!(view.lines, ["> abc", ""]);
        assert_eq!(view.cursor, LiveCursor { row: 1, col: 0 });
    }

    #[test]
    fn ignores_ansi_in_prompt_width() {
        let composer = make_composer("abc", 3);
        let view = composer.render("\x1b[36m>\x1b[0m ", 20);
        assert_eq!(view.cursor, LiveCursor { row: 0, col: 5 });
        assert_eq!(display_width(&view.lines[0]), 5);
    }

    #[test]
    fn moves_between_lines_and_preserves_column() {
        let mut composer = make_composer("abc\ndef", 6);
        assert!(composer.move_up());
        assert_eq!(composer.cursor(), 2);
        assert!(composer.move_down());
        assert_eq!(composer.cursor(), 6);
        assert!(!composer.move_down());
    }

    #[test]
    fn home_and_end_are_line_based() {
        let mut composer = make_composer("abc\ndef", 6);
        composer.move_home();
        assert_eq!(composer.cursor(), 4);
        composer.move_end();
        assert_eq!(composer.cursor(), 7);
    }

    #[test]
    fn selection_replaces_on_insert_and_delete() {
        let mut composer = make_composer("hello", 5);
        composer.move_home();
        composer.move_right_selecting();
        composer.move_right_selecting();
        assert_eq!(composer.selection_range(), Some(0..2));
        composer.insert_char('X');
        assert_eq!(composer.text(), "Xllo");
        assert_eq!(composer.cursor(), 1);
        assert_eq!(composer.selection_range(), None);

        let mut composer = make_composer("hello", 5);
        composer.move_home();
        composer.move_right_selecting();
        composer.move_right_selecting();
        assert!(composer.backspace());
        assert_eq!(composer.text(), "llo");
        assert_eq!(composer.cursor(), 0);
    }

    #[test]
    fn renders_multiline_and_selection() {
        let mut composer = make_composer("ab\ncd", 5);
        let view = composer.render("> ", 20);
        assert_eq!(view.lines, ["> ab", "cd"]);
        assert_eq!(view.cursor, LiveCursor { row: 1, col: 2 });

        composer.select_all();
        let view = composer.render("> ", 20);
        assert_eq!(
            view.lines,
            ["> \x1b[7mab\x1b[27m\x1b[0m", "\x1b[7mcd\x1b[27m\x1b[0m"]
        );
    }
}
