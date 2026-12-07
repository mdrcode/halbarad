use std::collections::VecDeque;

use zeroize::Zeroize;

use crate::renderer::LiveCursor;
use crate::text::{display_width, wrap_to_width};

const UNDO_LIMIT: usize = 100;

/// Editable single-line composer state with a byte cursor at char boundaries.
#[derive(Debug, Default)]
pub struct Composer {
    text: String,
    cursor: usize,
    undo: VecDeque<Snapshot>,
    redo: VecDeque<Snapshot>,
    sensitive: bool,
}

#[derive(Debug, Clone)]
struct Snapshot {
    text: String,
    cursor: usize,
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

    /// Enter or leave sensitive input mode. Entering clears the buffer and edit
    /// history so secrets are not kept in undo snapshots.
    pub fn set_sensitive(&mut self, sensitive: bool) {
        self.sensitive = sensitive;
        self.text.zeroize();
        self.cursor = 0;
        self.undo.clear();
        self.redo.clear();
    }

    pub fn is_sensitive(&self) -> bool {
        self.sensitive
    }

    pub fn insert_char(&mut self, ch: char) {
        self.checkpoint();
        self.text.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }

    pub fn insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.checkpoint();
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    /// Insert pasted text as a single logical line. Newlines, carriage returns,
    /// and tabs become spaces; other control characters are dropped.
    pub fn insert_paste(&mut self, text: &str) {
        let mut normalized = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();

        while let Some(ch) = chars.next() {
            match ch {
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    normalized.push(' ');
                }
                '\n' | '\t' => normalized.push(' '),
                ch if ch.is_control() => {}
                ch => normalized.push(ch),
            }
        }

        self.insert_str(&normalized);
    }

    pub fn backspace(&mut self) -> bool {
        let Some(previous) = self.previous_boundary(self.cursor) else {
            return false;
        };
        self.checkpoint();
        self.text.drain(previous..self.cursor);
        self.cursor = previous;
        true
    }

    pub fn delete(&mut self) -> bool {
        let Some(next) = self.next_boundary(self.cursor) else {
            return false;
        };
        self.checkpoint();
        self.text.drain(self.cursor..next);
        true
    }

    pub fn move_left(&mut self) -> bool {
        let Some(previous) = self.previous_boundary(self.cursor) else {
            return false;
        };
        self.cursor = previous;
        true
    }

    pub fn move_right(&mut self) -> bool {
        let Some(next) = self.next_boundary(self.cursor) else {
            return false;
        };
        self.cursor = next;
        true
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.text.len();
    }

    pub fn move_word_left(&mut self) {
        self.cursor = self.word_left_target();
    }

    pub fn move_word_right(&mut self) {
        self.cursor = self.word_right_target();
    }

    pub fn delete_word_left(&mut self) -> bool {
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
        let end = self.word_right_target();
        if end == self.cursor {
            return false;
        }
        self.checkpoint();
        self.text.drain(self.cursor..end);
        true
    }

    pub fn delete_to_start(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.checkpoint();
        self.text.drain(..self.cursor);
        self.cursor = 0;
        true
    }

    pub fn delete_to_end(&mut self) -> bool {
        if self.cursor == self.text.len() {
            return false;
        }
        self.checkpoint();
        self.text.truncate(self.cursor);
        true
    }

    pub fn clear(&mut self) {
        if self.text.is_empty() {
            return;
        }
        self.checkpoint();
        self.text.zeroize();
        self.cursor = 0;
    }

    pub fn set_text(&mut self, text: &str) {
        if self.text == text {
            self.cursor = text.len();
            return;
        }
        self.checkpoint();
        self.text.zeroize();
        self.text.push_str(text);
        self.cursor = self.text.len();
    }

    pub fn take(&mut self) -> String {
        self.cursor = 0;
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
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.cursor = snapshot.cursor;
    }

    /// Render the prompt and composer text, returning wrapped lines and the
    /// cursor relative to those lines.
    pub fn render(&self, prompt: &str, width: usize) -> ComposerView {
        self.render_text(prompt, width, &self.text, self.cursor)
    }

    /// Render a masked version without exposing the underlying text.
    pub fn render_masked(&self, prompt: &str, width: usize, mask: char) -> ComposerView {
        let visible = self.text.chars().map(|_| mask).collect::<String>();
        let cursor_chars = self.text[..self.cursor].chars().count();
        let cursor = visible
            .char_indices()
            .nth(cursor_chars)
            .map(|(index, _)| index)
            .unwrap_or(visible.len());
        self.render_text(prompt, width, &visible, cursor)
    }

    fn render_text(&self, prompt: &str, width: usize, text: &str, cursor: usize) -> ComposerView {
        let full = format!("{prompt}{text}");
        let before = format!("{prompt}{}", &text[..cursor]);
        let mut lines = wrap_to_width(&full, width);
        let before_rows = wrap_to_width(&before, width);

        let mut row = before_rows.len().saturating_sub(1);
        let mut col = display_width(before_rows.last().map(String::as_str).unwrap_or(""));
        if width > 0 && col >= width {
            row += 1;
            col = 0;
        }

        while row >= lines.len() {
            lines.push(String::new());
        }

        ComposerView {
            lines,
            cursor: LiveCursor {
                row: row.min(u16::MAX as usize) as u16,
                col: col.min(u16::MAX as usize) as u16,
            },
        }
    }

    fn previous_boundary(&self, index: usize) -> Option<usize> {
        self.text[..index]
            .chars()
            .next_back()
            .map(|ch| index - ch.len_utf8())
    }
    fn next_boundary(&self, index: usize) -> Option<usize> {
        self.text[index..]
            .chars()
            .next()
            .map(|ch| index + ch.len_utf8())
    }

    fn word_left_target(&self) -> usize {
        let mut index = self.cursor;

        while let Some(previous) = self.previous_boundary(index) {
            let ch = self.text[previous..index].chars().next().expect("char");
            if !ch.is_whitespace() {
                break;
            }
            index = previous;
        }

        while let Some(previous) = self.previous_boundary(index) {
            let ch = self.text[previous..index].chars().next().expect("char");
            if ch.is_whitespace() {
                break;
            }
            index = previous;
        }

        index
    }

    fn word_right_target(&self) -> usize {
        let mut index = self.cursor;

        while let Some(next) = self.next_boundary(index) {
            let ch = self.text[index..next].chars().next().expect("char");
            if !ch.is_whitespace() {
                break;
            }
            index = next;
        }

        while let Some(next) = self.next_boundary(index) {
            let ch = self.text[index..next].chars().next().expect("char");
            if ch.is_whitespace() {
                break;
            }
            index = next;
        }

        while let Some(next) = self.next_boundary(index) {
            let ch = self.text[index..next].chars().next().expect("char");
            if !ch.is_whitespace() {
                break;
            }
            index = next;
        }

        index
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
    fn normalizes_pasted_text() {
        let mut composer = Composer::new();
        composer.insert_paste("one\r\ntwo\tthree\u{7}four");
        assert_eq!(composer.text(), "one two threefour");
        assert_eq!(composer.cursor(), composer.text().len());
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
}
