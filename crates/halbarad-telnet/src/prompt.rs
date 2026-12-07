/// Line assembly with common MUD prompt replacement semantics.
///
/// Completed lines are emitted on LF. The current partial line stays available
/// as a prompt. A bare CR clears the prompt before the next character; CRLF
/// completes the existing line. Backspace and ANSI erase-in-line clear/edit the
/// prompt. SGR sequences are preserved; other ANSI controls are stripped.
///
/// Cursor-position redraw (`CSI A/B/C/D/G/H`) is not modeled yet.
#[derive(Debug, Default)]
pub struct PromptBuffer {
    current: Vec<u8>,
    state: State,
    csi: Vec<u8>,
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

impl PromptBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.current.is_empty()
    }

    pub fn current(&self) -> &[u8] {
        &self.current
    }

    pub fn feed(&mut self, bytes: &[u8], lines: &mut Vec<String>) {
        let mut index = 0;

        while index < bytes.len() {
            let byte = bytes[index];

            match self.state {
                State::Normal => match byte {
                    b'\r' => {
                        self.state = State::AfterCr;
                        index += 1;
                    }
                    b'\n' => {
                        self.emit_line(lines);
                        index += 1;
                    }
                    0x08 => {
                        self.pop_char();
                        index += 1;
                    }
                    0x1b => {
                        self.state = State::Escape;
                        index += 1;
                    }
                    _ => {
                        self.current.push(byte);
                        index += 1;
                    }
                },
                State::AfterCr => {
                    if byte == b'\n' {
                        self.emit_line(lines);
                        self.state = State::Normal;
                        index += 1;
                    } else {
                        self.current.clear();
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
                        self.finish_csi(byte);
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

    /// Take the current prompt line, if any.
    pub fn take(&mut self) -> Option<String> {
        if self.current.is_empty() {
            return None;
        }
        let text = String::from_utf8_lossy(&self.current);
        let text = text.trim_end_matches(['\r', '\n']).to_owned();
        self.current.clear();
        Some(text)
    }

    pub fn clear(&mut self) {
        self.current.clear();
        self.state = State::Normal;
        self.csi.clear();
    }

    fn emit_line(&mut self, lines: &mut Vec<String>) {
        let text = String::from_utf8_lossy(&self.current);
        lines.push(text.trim_end_matches(['\r', '\n']).to_owned());
        self.current.clear();
    }

    fn pop_char(&mut self) {
        if let Some((index, _)) = self.current.iter().enumerate().next_back() {
            let mut end = index;
            while end > 0 && (self.current[end] & 0b1100_0000) == 0b1000_0000 {
                end -= 1;
            }
            self.current.truncate(end);
        }
    }

    fn finish_csi(&mut self, final_byte: u8) {
        match final_byte {
            b'm' => {
                self.current.push(0x1b);
                self.current.push(b'[');
                self.current.extend_from_slice(&self.csi);
                self.current.push(b'm');
            }
            b'K' => self.current.clear(),
            _ => {}
        }
        self.csi.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(buffer: &mut PromptBuffer, bytes: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        buffer.feed(bytes, &mut lines);
        lines
    }

    #[test]
    fn completes_lines_and_keeps_prompt() {
        let mut buffer = PromptBuffer::new();
        assert_eq!(feed(&mut buffer, b"hello\nwor"), ["hello"]);
        assert_eq!(buffer.current(), b"wor");
        assert_eq!(buffer.take().as_deref(), Some("wor"));
    }

    #[test]
    fn cr_replaces_prompt_but_crlf_completes() {
        let mut buffer = PromptBuffer::new();
        assert_eq!(feed(&mut buffer, b"old\rnew"), Vec::<String>::new());
        assert_eq!(buffer.current(), b"new");

        assert_eq!(feed(&mut buffer, b"\r\n"), ["new"]);
        assert!(buffer.is_empty());
    }

    #[test]
    fn ansi_erase_and_sgr_are_handled() {
        let mut buffer = PromptBuffer::new();
        feed(&mut buffer, b"old\x1b[Knew");
        assert_eq!(buffer.current(), b"new");

        buffer.clear();
        feed(&mut buffer, b"\x1b[31mred\x1b[0m");
        assert_eq!(buffer.take().as_deref(), Some("\x1b[31mred\x1b[0m"));
    }

    #[test]
    fn backspace_removes_last_character() {
        let mut buffer = PromptBuffer::new();
        feed(&mut buffer, b"abc\x08d");
        assert_eq!(buffer.current(), b"abd");
    }

    #[test]
    fn handles_fragmented_crlf_and_ansi() {
        let mut buffer = PromptBuffer::new();
        assert_eq!(feed(&mut buffer, b"old\r"), Vec::<String>::new());
        assert_eq!(feed(&mut buffer, b"\n"), ["old"]);
        assert_eq!(feed(&mut buffer, b"new\x1b["), Vec::<String>::new());
        feed(&mut buffer, b"Knext");
        assert_eq!(buffer.current(), b"next");
    }
}
