use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

/// Last-line-of-defense limit for lines composed for display after mutation.
const MAX_MUTATED_LINE_GRAPHEMES: usize = 4096;

#[derive(Clone, Debug, Default)]
pub(crate) struct LineMutation {
    pub(crate) gag: bool,
    pub(crate) rewrite: Option<String>,
    pub(crate) appends: Vec<String>,
    pub(crate) styles: Vec<StyleSpan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LineOutcome {
    Unchanged,
    Gag,
    Replace(String),
}

#[derive(Clone, Debug)]
pub(crate) struct StyleSpan {
    pub(crate) range: Option<Range<usize>>,
    pub(crate) sgr: String,
}

#[derive(Clone, Debug)]
pub(crate) struct StyledLine {
    cells: Vec<StyledCell>,
    pub(crate) is_prompt: bool,
}

#[derive(Clone, Debug)]
struct StyledCell {
    text: String,
    style: String,
}

impl StyledLine {
    pub(crate) fn parse_ansi(text: &str, is_prompt: bool) -> Self {
        Self::parse_with_style(text, "", is_prompt)
    }

    fn parse_with_style(text: &str, initial_style: &str, is_prompt: bool) -> Self {
        let mut cells = Vec::new();
        let mut style = initial_style.to_owned();
        let bytes = text.as_bytes();
        let mut index = 0;

        while index < bytes.len() {
            if bytes[index] == 0x1b {
                if let Some((kind, end)) = escape_at(text, index) {
                    if let EscapeKind::Sgr(sequence) = kind {
                        apply_sgr(&mut style, sequence);
                    }
                    index = end;
                    continue;
                }
                index += 1;
                continue;
            }

            let start = index;
            let mut end = index;
            for (offset, ch) in text[index..].char_indices() {
                if ch == '\x1b' || ch.is_control() {
                    end = index + offset;
                    break;
                }
                end = index + offset + ch.len_utf8();
            }

            if end == start {
                index += text[start..].chars().next().map_or(1, char::len_utf8);
                continue;
            }

            for grapheme in text[start..end].graphemes(true) {
                cells.push(StyledCell {
                    text: grapheme.to_owned(),
                    style: style.clone(),
                });
            }
            index = end;
        }

        Self { cells, is_prompt }
    }

    pub(crate) fn plain_text(&self) -> String {
        self.cells.iter().map(|cell| cell.text.as_str()).collect()
    }

    pub(crate) fn to_ansi(&self) -> String {
        if self.cells.len() > MAX_MUTATED_LINE_GRAPHEMES {
            tracing::warn!(
                graphemes = self.cells.len(),
                limit = MAX_MUTATED_LINE_GRAPHEMES,
                "mutated line truncated for display"
            );
        }
        let mut output = String::new();
        let mut active_style = String::new();

        for cell in self.cells.iter().take(MAX_MUTATED_LINE_GRAPHEMES) {
            if cell.style != active_style {
                if !active_style.is_empty() {
                    output.push_str("\x1b[0m");
                }
                output.push_str(&cell.style);
                active_style.clone_from(&cell.style);
            }
            output.push_str(&cell.text);
        }

        if !active_style.is_empty() {
            output.push_str("\x1b[0m");
        }
        output
    }

    fn tail_style(&self) -> String {
        self.cells
            .last()
            .map_or_else(String::new, |cell| cell.style.clone())
    }

    fn append(&mut self, text: &str) {
        let tail = self.tail_style();
        let extra = Self::parse_with_style(text, &tail, false);
        self.cells.extend(extra.cells);
    }

    fn apply_style(&mut self, span: &StyleSpan) {
        let range = span
            .range
            .as_ref()
            .map_or(0..self.cells.len(), |range| self.cell_range(range.clone()));
        for cell in &mut self.cells[range] {
            cell.style.push_str(&span.sgr);
        }
    }

    fn cell_range(&self, bytes: Range<usize>) -> Range<usize> {
        let start = bytes.start;
        let end = bytes.end.max(start);
        let mut offset = 0;
        let mut first = None;
        let mut last = None;

        for (index, cell) in self.cells.iter().enumerate() {
            let cell_start = offset;
            offset += cell.text.len();
            if offset > start && cell_start < end {
                first.get_or_insert(index);
                last = Some(index);
            }
        }

        match (first, last) {
            (Some(first), Some(last)) => first..last + 1,
            _ => 0..0,
        }
    }
}

impl LineMutation {
    pub(crate) fn apply(&self, mut line: StyledLine) -> LineOutcome {
        if line.is_prompt {
            return LineOutcome::Unchanged;
        }
        if self.gag {
            return LineOutcome::Gag;
        }
        if let Some(rewrite) = &self.rewrite {
            return LineOutcome::Replace(StyledLine::parse_ansi(rewrite, false).to_ansi());
        }
        if self.styles.is_empty() && self.appends.is_empty() {
            return LineOutcome::Unchanged;
        }

        for span in &self.styles {
            line.apply_style(span);
        }
        for suffix in &self.appends {
            line.append(suffix);
        }
        LineOutcome::Replace(line.to_ansi())
    }
}

enum EscapeKind<'a> {
    Sgr(&'a str),
    Other,
}

fn escape_at(text: &str, index: usize) -> Option<(EscapeKind<'_>, usize)> {
    let bytes = text.as_bytes();
    if bytes.get(index) != Some(&0x1b) {
        return None;
    }
    match bytes.get(index + 1)? {
        b'[' => {
            let mut end = index + 2;
            while end < bytes.len() && (0x20..=0x3f).contains(&bytes[end]) {
                end += 1;
            }
            if end < bytes.len() && (0x40..=0x7e).contains(&bytes[end]) {
                let sequence_end = end + 1;
                if bytes[end] == b'm' {
                    Some((EscapeKind::Sgr(&text[index..sequence_end]), sequence_end))
                } else {
                    Some((EscapeKind::Other, sequence_end))
                }
            } else {
                Some((EscapeKind::Other, bytes.len()))
            }
        }
        b']' => {
            let mut end = index + 2;
            while end < bytes.len() {
                if bytes[end] == 0x07 {
                    end += 1;
                    break;
                }
                if bytes[end] == 0x1b && bytes.get(end + 1) == Some(&b'\\') {
                    end += 2;
                    break;
                }
                end += 1;
            }
            Some((EscapeKind::Other, end))
        }
        _ => Some((EscapeKind::Other, (index + 2).min(bytes.len()))),
    }
}

fn apply_sgr(style: &mut String, sequence: &str) {
    let params = sequence
        .strip_prefix("\x1b[")
        .and_then(|sequence| sequence.strip_suffix('m'))
        .unwrap_or("");

    if params.is_empty() || params == "0" || params == "00" {
        style.clear();
        return;
    }

    if params.starts_with("0;") {
        style.clear();
        style.push_str(sequence);
    } else {
        style.push_str(sequence);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gag_is_absorbing_and_ignores_rewrite() {
        let line = StyledLine::parse_ansi("hello", false);
        let mutation = LineMutation {
            gag: true,
            rewrite: Some("replacement".to_owned()),
            ..LineMutation::default()
        };
        assert_eq!(mutation.apply(line), LineOutcome::Gag);
    }

    #[test]
    fn rewrite_is_last_writer_and_suppresses_minor_mutations() {
        let line = StyledLine::parse_ansi("hello", false);
        let mutation = LineMutation {
            rewrite: Some("\x1b[31mred\x1b[0m".to_owned()),
            appends: vec![" suffix".to_owned()],
            styles: vec![StyleSpan {
                range: None,
                sgr: "\x1b[1m".to_owned(),
            }],
            ..LineMutation::default()
        };
        assert_eq!(
            mutation.apply(line),
            LineOutcome::Replace("\x1b[31mred\x1b[0m".to_owned())
        );
    }

    #[test]
    fn appends_inherit_the_tail_style() {
        let line = StyledLine::parse_ansi("\x1b[35mpink\x1b[0m", false);
        let mutation = LineMutation {
            appends: vec![" suffix".to_owned()],
            ..LineMutation::default()
        };
        let LineOutcome::Replace(rendered) = mutation.apply(line) else {
            panic!("expected a replacement");
        };
        assert_eq!(rendered, "\x1b[35mpink suffix\x1b[0m");
    }

    #[test]
    fn styles_apply_before_appends() {
        let line = StyledLine::parse_ansi("pink", false);
        let mutation = LineMutation {
            styles: vec![StyleSpan {
                range: None,
                sgr: "\x1b[35m".to_owned(),
            }],
            appends: vec![" suffix".to_owned()],
            ..LineMutation::default()
        };
        let LineOutcome::Replace(rendered) = mutation.apply(line) else {
            panic!("expected a replacement");
        };
        assert_eq!(rendered, "\x1b[35mpink suffix\x1b[0m");
    }

    #[test]
    fn composed_lines_are_truncated_at_the_display_limit() {
        let oversized = format!(
            "\x1b[31m{}\x1b[0m",
            "x".repeat(MAX_MUTATED_LINE_GRAPHEMES + 17)
        );
        let line = StyledLine::parse_ansi("ignored", false);
        let mutation = LineMutation {
            rewrite: Some(oversized),
            ..LineMutation::default()
        };
        let LineOutcome::Replace(rendered) = mutation.apply(line) else {
            panic!("expected a replacement");
        };
        assert_eq!(rendered.matches('x').count(), MAX_MUTATED_LINE_GRAPHEMES);
        assert!(rendered.ends_with("\x1b[0m"));
    }

    #[test]
    fn style_match_only_styles_the_selected_range() {
        let line = StyledLine::parse_ansi("one two", false);
        let mutation = LineMutation {
            styles: vec![StyleSpan {
                range: Some(4..7),
                sgr: "\x1b[1m".to_owned(),
            }],
            ..LineMutation::default()
        };
        let LineOutcome::Replace(rendered) = mutation.apply(line) else {
            panic!("expected a replacement");
        };
        assert_eq!(rendered, "one \x1b[1mtwo\x1b[0m");
    }
}
