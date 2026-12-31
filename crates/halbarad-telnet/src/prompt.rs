use halbarad_text::{ansi, char_width, display_width, grapheme_count};

/// Line assembly with common MUD prompt replacement semantics.
///
/// Completed lines are emitted on LF. The current partial line stays available
/// as a prompt. A bare CR clears the prompt before the next character; CRLF
/// completes the existing line. Backspace and ANSI erase/edit controls modify
/// the prompt. SGR sequences are preserved per cell; other ANSI controls are
/// consumed. Cursor movement supports CSI C/D/G/H/f; CSI A/B are ignored.
///
/// Once a prompt has been snapshotted for display, later output content starts
/// a new line instead of being glued to the displayed prompt. Prompt edits via
/// CR, backspace, or cursor/erase controls still update that prompt in place.
#[derive(Debug)]
pub struct ServerOutputBuffer {
    cells: Vec<Cell>,
    cursor: usize,
    style: String,
    state: State,
    csi: Vec<u8>,
    utf8: Vec<u8>,
    generation: u64,
    prompt_visible: bool,
    prompt_edited: bool,
}

/// A completed line from the prompt buffer and the prompt generation it came
/// from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerLine {
    pub text: String,
    pub generation: u64,
}

/// The current live prompt and its generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerPromptSnapshot {
    pub text: String,
    pub generation: u64,
}

impl Default for ServerOutputBuffer {
    fn default() -> Self {
        Self {
            cells: Vec::new(),
            cursor: 0,
            style: String::new(),
            state: State::Normal,
            csi: Vec::new(),
            utf8: Vec::new(),
            generation: 1,
            prompt_visible: false,
            prompt_edited: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Cell {
    text: String,
    width: u8,
    continuation: bool,
    style: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Normal,
    AfterCr,
    Escape,
    Csi,
    Osc,
    OscEscape,
}

impl ServerOutputBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshot the current prompt together with its generation without
    /// consuming its cells, so later ANSI redraw can still edit the same line.
    pub fn snapshot_prompt(&mut self) -> Option<ServerPromptSnapshot> {
        if self.cells.is_empty() {
            self.prompt_visible = false;
            self.prompt_edited = false;
            return None;
        }
        self.prompt_visible = true;
        self.prompt_edited = false;
        Some(ServerPromptSnapshot {
            text: self.render(),
            generation: self.generation,
        })
    }

    /// Whether an unterminated partial line is waiting to be snapshotted as a prompt.
    pub fn has_unsettled_partial(&self) -> bool {
        !self.cells.is_empty() && !self.prompt_visible
    }

    /// Feed bytes, appending completed lines tagged with their prompt generation.
    pub fn feed(&mut self, bytes: &[u8], lines: &mut Vec<ServerLine>) {
        let mut index = 0;

        while index < bytes.len() {
            let byte = bytes[index];

            match self.state {
                State::Normal => match byte {
                    b'\r' => {
                        self.state = State::AfterCr;
                        if self.prompt_visible {
                            self.prompt_edited = true;
                        }
                        index += 1;
                    }
                    b'\n' => {
                        self.emit_line(lines);
                        index += 1;
                    }
                    0x08 => {
                        self.backspace();
                        if self.prompt_visible {
                            self.prompt_edited = true;
                        }
                        index += 1;
                    }
                    0x1b => {
                        self.flush_utf8();
                        self.state = State::Escape;
                        index += 1;
                    }
                    0x00..=0x1f | 0x7f => index += 1,
                    0x80..=0xff => {
                        self.settle_visible_prompt(lines);
                        self.utf8.push(byte);
                        self.decode_utf8();
                        index += 1;
                    }
                    _ => {
                        self.settle_visible_prompt(lines);
                        self.write_char(byte as char);
                        index += 1;
                    }
                },
                State::AfterCr => {
                    if byte == b'\n' {
                        self.emit_line(lines);
                        self.state = State::Normal;
                        index += 1;
                    } else {
                        self.reset_prompt();
                        if self.prompt_visible {
                            self.prompt_edited = true;
                        }
                        self.state = State::Normal;
                    }
                }
                State::Escape => match byte {
                    b'[' => {
                        self.csi.clear();
                        self.state = State::Csi;
                        index += 1;
                    }
                    b']' => {
                        self.state = State::Osc;
                        index += 1;
                    }
                    _ => {
                        self.state = State::Normal;
                        index += 1;
                    }
                },
                State::Csi => {
                    if (0x40..=0x7e).contains(&byte) {
                        self.finish_csi(byte, lines);
                        self.state = State::Normal;
                    } else {
                        self.csi.push(byte);
                    }
                    index += 1;
                }
                State::Osc => {
                    if byte == 0x07 {
                        self.state = State::Normal;
                    } else if byte == 0x1b {
                        self.state = State::OscEscape;
                    }
                    index += 1;
                }
                State::OscEscape => {
                    if byte == b'\\' {
                        self.state = State::Normal;
                    } else {
                        self.state = State::Osc;
                    }
                    index += 1;
                }
            }
        }
    }

    /// Take the current prompt together with its generation.
    pub fn take_prompt(&mut self) -> Option<ServerLine> {
        let prompt = self.snapshot_prompt()?;
        self.reset_prompt();
        self.prompt_visible = false;
        self.prompt_edited = false;
        Some(ServerLine {
            text: prompt.text,
            generation: prompt.generation,
        })
    }

    /// Discard a displayed prompt when the client sends input, preserving any
    /// in-progress output line that has not been shown as a prompt.
    pub fn clear_visible_prompt(&mut self) {
        if self.prompt_visible {
            self.clear();
        }
    }

    pub fn clear(&mut self) {
        self.reset_prompt();
        self.state = State::Normal;
        self.csi.clear();
        self.utf8.clear();
        self.prompt_visible = false;
        self.prompt_edited = false;
    }

    fn reset_prompt(&mut self) {
        self.cells.clear();
        self.cursor = 0;
        self.style.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    fn settle_visible_prompt(&mut self, lines: &mut Vec<ServerLine>) {
        if self.prompt_visible && !self.prompt_edited && !self.cells.is_empty() {
            self.emit_line(lines);
        }
    }

    fn emit_line(&mut self, lines: &mut Vec<ServerLine>) {
        lines.push(ServerLine {
            text: self.render(),
            generation: self.generation,
        });
        self.reset_prompt();
        self.prompt_visible = false;
        self.prompt_edited = false;
    }

    fn render(&self) -> String {
        let mut output = String::new();
        let mut active_style = String::new();

        for cell in &self.cells {
            if cell.continuation {
                continue;
            }

            let text = if cell.text.is_empty() {
                " "
            } else {
                cell.text.as_str()
            };

            if cell.style != active_style {
                if !active_style.is_empty() {
                    output.push_str("\x1b[0m");
                }
                output.push_str(&cell.style);
                active_style.clone_from(&cell.style);
            }
            output.push_str(text);
        }

        if !active_style.is_empty() {
            output.push_str("\x1b[0m");
        }
        output
    }

    fn decode_utf8(&mut self) {
        if self.utf8.is_empty() {
            return;
        }
        match std::str::from_utf8(&self.utf8) {
            Ok(_) => {
                let bytes = std::mem::take(&mut self.utf8);
                let text = String::from_utf8_lossy(&bytes).into_owned();
                for ch in text.chars() {
                    self.write_char(ch);
                }
            }
            Err(error) if error.error_len().is_none() => {}
            Err(_) => {
                let bytes = std::mem::take(&mut self.utf8);
                let text = String::from_utf8_lossy(&bytes).into_owned();
                for ch in text.chars() {
                    self.write_char(ch);
                }
            }
        }
    }

    fn flush_utf8(&mut self) {
        if self.utf8.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(&self.utf8).into_owned();
        for ch in text.chars() {
            self.write_char(ch);
        }
        self.utf8.clear();
    }

    fn write_char(&mut self, ch: char) {
        if let Some(index) = self.previous_primary_index() {
            let mut candidate = self.cells[index].text.clone();
            candidate.push(ch);
            if grapheme_count(&candidate) == 1 {
                self.replace_primary(index, candidate);
                return;
            }
        }

        let width = char_width(ch);
        if width == 0 {
            return;
        }

        self.pad_to_cursor();
        for index in self.cursor..self.cursor + width {
            self.clear_glyph_at(index);
        }
        while self.cells.len() < self.cursor + width {
            self.cells.push(Cell {
                text: " ".to_owned(),
                width: 1,
                continuation: false,
                style: String::new(),
            });
        }

        let style = self.style.clone();
        self.cells[self.cursor] = Cell {
            text: ch.to_string(),
            width: width as u8,
            continuation: false,
            style: style.clone(),
        };
        for offset in 1..width {
            self.cells[self.cursor + offset] = Cell {
                text: String::new(),
                width: 0,
                continuation: true,
                style: style.clone(),
            };
        }
        self.cursor += width;
    }

    fn previous_primary_index(&self) -> Option<usize> {
        if self.cursor == 0 {
            return None;
        }
        let mut index = self.cursor - 1;
        if self.cells.get(index).is_some_and(|cell| cell.continuation) {
            index = index.saturating_sub(1);
        }
        self.cells.get(index).map(|_| index)
    }

    fn replace_primary(&mut self, index: usize, text: String) {
        let old_width = self.cells[index].width.max(1) as usize;
        let new_width = display_width(&text).max(1);
        let style = self.cells[index].style.clone();
        let cursor_at_end = self.cursor == index + old_width;

        if new_width > old_width {
            let delta = new_width - old_width;
            let insert_at = index + old_width;
            for _ in 0..delta {
                self.cells.insert(
                    insert_at,
                    Cell {
                        text: String::new(),
                        width: 0,
                        continuation: true,
                        style: style.clone(),
                    },
                );
            }
            if cursor_at_end {
                self.cursor += delta;
            }
        } else if new_width < old_width {
            let delta = old_width - new_width;
            self.cells.drain(index + new_width..index + old_width);
            if cursor_at_end {
                self.cursor -= delta;
            }
        }

        self.cells[index] = Cell {
            text,
            width: new_width as u8,
            continuation: false,
            style: style.clone(),
        };
        for offset in 1..new_width {
            self.cells[index + offset] = Cell {
                text: String::new(),
                width: 0,
                continuation: true,
                style: style.clone(),
            };
        }
    }

    fn pad_to_cursor(&mut self) {
        while self.cells.len() < self.cursor {
            self.cells.push(Cell {
                text: " ".to_owned(),
                width: 1,
                continuation: false,
                style: String::new(),
            });
        }
    }

    fn clear_glyph_at(&mut self, index: usize) {
        if index >= self.cells.len() {
            return;
        }
        let start = if self.cells[index].continuation {
            index.saturating_sub(1)
        } else {
            index
        };
        let width = self.cells[start].width.max(1) as usize;
        let end = (start + width).min(self.cells.len());
        for cell in &mut self.cells[start..end] {
            cell.text = " ".to_owned();
            cell.width = 1;
            cell.continuation = false;
            cell.style.clear();
        }
    }

    fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let mut start = self.cursor - 1;
        if self.cells.get(start).is_some_and(|cell| cell.continuation) {
            start = start.saturating_sub(1);
        }
        let width = self.cells[start].width.max(1) as usize;
        let end = (start + width).min(self.cells.len());
        self.cells.drain(start..end);
        self.cursor = start;
    }

    fn finish_csi(&mut self, final_byte: u8, lines: &mut Vec<ServerLine>) {
        if final_byte == b'm' && self.prompt_visible && !self.prompt_edited {
            self.emit_line(lines);
        }
        match final_byte {
            b'm' => self.apply_sgr(),
            b'K' => self.erase_in_line(self.first_param(0)),
            b'J' => self.erase_in_display(self.first_param(0)),
            b'C' => {
                self.cursor += self.first_param(1);
            }
            b'D' => {
                self.cursor = self.cursor.saturating_sub(self.first_param(1));
            }
            b'G' => {
                self.cursor = self.first_param(1).saturating_sub(1);
            }
            b'H' | b'f' => {
                let column = self.param(1, 1);
                self.cursor = column.saturating_sub(1);
            }
            b'A' | b'B' => {}
            _ => {}
        }
        if self.prompt_visible
            && matches!(final_byte, b'K' | b'J' | b'C' | b'D' | b'G' | b'H' | b'f')
        {
            self.prompt_edited = true;
        }
        self.csi.clear();
    }

    fn apply_sgr(&mut self) {
        let params = self.csi_string();
        let sequence = format!("\x1b[{params}m");
        ansi::apply_sgr(&mut self.style, &sequence);
    }

    fn erase_in_line(&mut self, mode: usize) {
        match mode {
            0 => {
                self.cells.truncate(self.cursor);
            }
            1 => {
                let end = self.cursor.min(self.cells.len());
                for cell in &mut self.cells[..end] {
                    cell.text = " ".to_owned();
                    cell.width = 1;
                    cell.continuation = false;
                    cell.style.clear();
                }
                self.cursor = 0;
            }
            _ => {
                self.cells.clear();
                self.cursor = 0;
            }
        }
    }

    fn erase_in_display(&mut self, mode: usize) {
        match mode {
            0 => self.cells.truncate(self.cursor),
            _ => {
                self.cells.clear();
                self.cursor = 0;
            }
        }
    }

    fn csi_string(&self) -> String {
        String::from_utf8_lossy(&self.csi).into_owned()
    }

    fn first_param(&self, default: usize) -> usize {
        self.param(0, default)
    }

    fn param(&self, index: usize, default: usize) -> usize {
        let params = self.csi_string();
        params
            .split(';')
            .nth(index)
            .and_then(|part| part.parse().ok())
            .unwrap_or(default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(buffer: &mut ServerOutputBuffer, bytes: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        buffer.feed(bytes, &mut lines);
        lines.into_iter().map(|line| line.text).collect()
    }

    #[test]
    fn lines_carry_the_prompt_generation() {
        let mut buffer = ServerOutputBuffer::new();
        let mut lines = Vec::new();
        buffer.feed(b"old\r\nnew", &mut lines);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "old");
        let old_generation = lines[0].generation;
        let snapshot = buffer.snapshot_prompt().unwrap();
        assert_eq!(snapshot.text, "new");
        assert!(snapshot.generation > old_generation);
    }

    #[test]
    fn tracks_unsettled_partial_until_snapshotted() {
        let mut buffer = ServerOutputBuffer::new();
        assert!(!buffer.has_unsettled_partial());
        feed(&mut buffer, b"prompt> ");
        assert!(buffer.has_unsettled_partial());
        assert_eq!(buffer.snapshot_prompt().unwrap().text, "prompt> ");
        assert!(!buffer.has_unsettled_partial());
    }

    #[test]
    fn completes_lines_and_keeps_prompt() {
        let mut buffer = ServerOutputBuffer::new();
        assert_eq!(feed(&mut buffer, b"hello\nwor"), ["hello"]);
        assert_eq!(buffer.render(), "wor");
        assert_eq!(
            buffer.take_prompt().map(|prompt| prompt.text).as_deref(),
            Some("wor")
        );
    }

    #[test]
    fn cr_replaces_prompt_but_crlf_completes() {
        let mut buffer = ServerOutputBuffer::new();
        assert_eq!(feed(&mut buffer, b"old\rnew"), Vec::<String>::new());
        assert_eq!(buffer.render(), "new");

        assert_eq!(feed(&mut buffer, b"\r\n"), ["new"]);
        assert!(buffer.snapshot_prompt().is_none());
    }

    #[test]
    fn ansi_erase_and_sgr_are_handled() {
        let mut buffer = ServerOutputBuffer::new();
        feed(&mut buffer, b"old\x1b[2Knew");
        assert_eq!(buffer.render(), "new");

        buffer.clear();
        feed(&mut buffer, b"\x1b[31mred\x1b[0m");
        assert!(buffer.render().contains("\x1b[31mred"));
        assert!(buffer.render().ends_with("\x1b[0m"));
    }

    #[test]
    fn backspace_removes_last_character() {
        let mut buffer = ServerOutputBuffer::new();
        feed(&mut buffer, b"abc\x08d");
        assert_eq!(buffer.render(), "abd");
    }

    #[test]
    fn handles_fragmented_crlf_and_ansi() {
        let mut buffer = ServerOutputBuffer::new();
        assert_eq!(feed(&mut buffer, b"old\r"), Vec::<String>::new());
        assert_eq!(feed(&mut buffer, b"\n"), ["old"]);
        assert_eq!(feed(&mut buffer, b"new\x1b["), Vec::<String>::new());
        feed(&mut buffer, b"2Knext");
        assert_eq!(buffer.render(), "next");
    }

    #[test]
    fn moves_cursor_and_overwrites() {
        let mut buffer = ServerOutputBuffer::new();
        feed(&mut buffer, b"abc\x1b[2DX");
        assert_eq!(buffer.render(), "aXc");

        feed(&mut buffer, b"\x1b[6GZ");
        assert_eq!(buffer.render(), "aXc  Z");

        feed(&mut buffer, b"\x1b[1;2HQ");
        assert_eq!(buffer.render(), "aQc  Z");
    }

    #[test]
    fn erases_from_cursor_to_end() {
        let mut buffer = ServerOutputBuffer::new();
        feed(&mut buffer, b"abcdef\x1b[4G\x1b[0K");
        assert_eq!(buffer.render(), "abc");
    }

    #[test]
    fn cursor_redraw_preserves_previous_prompt() {
        let mut buffer = ServerOutputBuffer::new();
        feed(&mut buffer, b"ABC");
        assert_eq!(
            buffer
                .snapshot_prompt()
                .map(|prompt| prompt.text)
                .as_deref(),
            Some("ABC")
        );
        feed(&mut buffer, b"\x1b[2GX");
        assert_eq!(
            buffer
                .snapshot_prompt()
                .map(|prompt| prompt.text)
                .as_deref(),
            Some("AXC")
        );
        feed(&mut buffer, b"\x1b[1GZ");
        assert_eq!(
            buffer
                .snapshot_prompt()
                .map(|prompt| prompt.text)
                .as_deref(),
            Some("ZXC")
        );
    }

    #[test]
    fn handles_grapheme_clusters() {
        let family = "👨‍👩‍👧‍👦";
        let mut buffer = ServerOutputBuffer::new();
        let bytes = format!("{family}b").into_bytes();
        feed(&mut buffer, &bytes[..4]);
        feed(&mut buffer, &bytes[4..]);
        assert_eq!(buffer.render(), format!("{family}b"));

        feed(&mut buffer, b"\x08");
        assert_eq!(buffer.render(), family);
        feed(&mut buffer, b"\x08");
        assert!(buffer.snapshot_prompt().is_none());

        buffer.clear();
        feed(&mut buffer, "❤️".as_bytes());
        assert_eq!(buffer.render(), "❤️");
        feed(&mut buffer, b"\x08");
        assert!(buffer.snapshot_prompt().is_none());
    }

    #[test]
    fn handles_wide_characters() {
        let mut buffer = ServerOutputBuffer::new();
        feed(&mut buffer, "a界b".as_bytes());
        assert_eq!(buffer.render(), "a界b");
        feed(&mut buffer, b"\x1b[2G\x1b[0K");
        assert_eq!(buffer.render(), "a");
    }

    #[test]
    fn output_after_snapshotted_prompt_starts_a_new_line() {
        let mut buffer = ServerOutputBuffer::new();
        let mut lines = Vec::new();
        buffer.feed(b"*#- cRsW>", &mut lines);
        let prompt = buffer.snapshot_prompt().unwrap();
        assert_eq!(prompt.text, "*#- cRsW>");

        buffer.feed(b"\x1b[32mMaster Road\x1b[0m\r\n", &mut lines);

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "*#- cRsW>");
        assert_eq!(lines[0].generation, prompt.generation);
        assert_eq!(lines[1].text, "\x1b[32mMaster Road\x1b[0m");
        assert_eq!(lines[1].generation, prompt.generation + 1);
    }

    #[test]
    fn send_boundary_preserves_partial_output_and_clears_only_visible_prompt() {
        let mut buffer = ServerOutputBuffer::new();
        let mut lines = Vec::new();
        buffer.feed(b"first\r\n   ", &mut lines);
        lines.clear();

        buffer.clear_visible_prompt();
        buffer.feed(b"   Epona\r\n", &mut lines);
        assert_eq!(
            lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>(),
            ["      Epona"]
        );

        lines.clear();
        buffer.feed(b"prompt> ", &mut lines);
        let prompt = buffer.snapshot_prompt().unwrap();
        buffer.clear_visible_prompt();
        buffer.feed(b"next\r\n", &mut lines);
        assert_eq!(lines[0].text, "next");
        assert!(lines[0].generation > prompt.generation);
    }
}
