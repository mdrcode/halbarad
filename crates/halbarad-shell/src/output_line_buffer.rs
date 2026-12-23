/// Line assembly buffer for raw output that arrives in arbitrary chunks.
///
/// Complete lines are drained by the application and committed to history; the
/// partial tail stays in the dock until more data arrives or the output ends.
#[derive(Debug, Default)]
pub struct OutputLineBuffer {
    complete: Vec<String>,
    partial: String,
}

impl OutputLineBuffer {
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

    /// Drain complete lines for insertion into history.
    pub fn take_complete(&mut self) -> Vec<String> {
        std::mem::take(&mut self.complete)
    }

    /// The incomplete output line waiting for a newline.
    pub fn partial(&self) -> &str {
        &self.partial
    }

    /// Finish the output, returning any remaining partial line as complete.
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_across_chunks_and_drains_complete_lines() {
        let mut stream = OutputLineBuffer::new();
        stream.push_chunk("hel");
        stream.push_chunk("lo\nwor");
        assert_eq!(stream.partial(), "wor");
        assert_eq!(stream.take_complete(), ["hello"]);
        assert_eq!(stream.partial(), "wor");
    }

    #[test]
    fn handles_crlf_split_across_chunks() {
        let mut stream = OutputLineBuffer::new();
        stream.push_chunk("one\r");
        stream.push_chunk("\ntwo\r\n");
        assert_eq!(stream.take_complete(), ["one", "two"]);
    }

    #[test]
    fn finish_moves_partial_into_complete() {
        let mut stream = OutputLineBuffer::new();
        stream.push_chunk("one\ntwo");
        assert_eq!(stream.finish(), ["one", "two"]);
        assert_eq!(stream.partial(), "");
        assert!(stream.take_complete().is_empty());
    }

    #[test]
    fn empty_lines_are_preserved() {
        let mut stream = OutputLineBuffer::new();
        stream.push_chunk("one\n\nthree\n");
        assert_eq!(stream.take_complete(), ["one", "", "three"]);
    }
}
