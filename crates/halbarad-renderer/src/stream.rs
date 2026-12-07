/// Streaming text buffer for output that arrives in arbitrary chunks.
///
/// Complete lines are drained by the application and committed to history; the
/// partial tail stays in the dock until more data arrives or the stream ends.
#[derive(Debug, Default)]
pub struct StreamBuffer {
    complete: Vec<String>,
    partial: String,
}

impl StreamBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_chunk(&mut self, chunk: &str) {
        let mut start = 0;

        for (index, ch) in chunk.char_indices() {
            if ch != '\n' {
                continue;
            }

            self.partial.push_str(&chunk[start..index]);
            let mut line = std::mem::take(&mut self.partial);
            if line.ends_with('\r') {
                line.pop();
            }
            self.complete.push(line);
            start = index + 1;
        }

        self.partial.push_str(&chunk[start..]);
    }

    /// Current complete lines waiting to be committed.
    pub fn complete(&self) -> &[String] {
        &self.complete
    }

    /// Drain complete lines for insertion into history.
    pub fn take_complete(&mut self) -> Vec<String> {
        std::mem::take(&mut self.complete)
    }

    /// The incomplete tail of the stream.
    pub fn partial(&self) -> &str {
        &self.partial
    }

    /// Live lines for the dock: pending complete lines plus the partial tail.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = self.complete.clone();
        if !self.partial.is_empty() {
            lines.push(self.partial.clone());
        }
        lines
    }

    /// Finish the stream, returning any remaining partial line as complete.
    pub fn finish(&mut self) -> Vec<String> {
        if !self.partial.is_empty() {
            let mut line = std::mem::take(&mut self.partial);
            if line.ends_with('\r') {
                line.pop();
            }
            self.complete.push(line);
        }
        self.take_complete()
    }

    pub fn clear(&mut self) {
        self.complete.clear();
        self.partial.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_across_chunks_and_drains_complete_lines() {
        let mut stream = StreamBuffer::new();
        stream.push_chunk("hel");
        stream.push_chunk("lo\nwor");
        assert_eq!(stream.complete(), ["hello"]);
        assert_eq!(stream.partial(), "wor");
        assert_eq!(stream.lines(), ["hello", "wor"]);

        let complete = stream.take_complete();
        assert_eq!(complete, ["hello"]);
        assert_eq!(stream.lines(), ["wor"]);
    }

    #[test]
    fn handles_crlf_split_across_chunks() {
        let mut stream = StreamBuffer::new();
        stream.push_chunk("one\r");
        stream.push_chunk("\ntwo\r\n");
        assert_eq!(stream.take_complete(), ["one", "two"]);
    }

    #[test]
    fn finish_moves_partial_into_complete() {
        let mut stream = StreamBuffer::new();
        stream.push_chunk("one\ntwo");
        assert_eq!(stream.finish(), ["one", "two"]);
        assert_eq!(stream.partial(), "");
        assert!(stream.complete().is_empty());
    }

    #[test]
    fn empty_lines_are_preserved() {
        let mut stream = StreamBuffer::new();
        stream.push_chunk("one\n\nthree\n");
        assert_eq!(stream.take_complete(), ["one", "", "three"]);
    }
}
