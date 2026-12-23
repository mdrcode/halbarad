//! Incremental reverse search over submitted input history.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::InputHistory;

/// Active incremental reverse search over submitted input history.
///
/// `displayed` is an age from newest, so restoring older history does not
/// shift the active match.
#[derive(Debug, Default)]
pub(crate) struct HistorySearch {
    query: String,
    displayed: Option<usize>,
    matched: bool,
    highlight: Option<Range<usize>>,
}

impl HistorySearch {
    pub(crate) fn begin(history: &InputHistory) -> Self {
        let mut search = Self::default();
        search.recompute(history);
        search
    }

    pub(crate) fn query(&self) -> &str {
        &self.query
    }

    pub(crate) fn is_failed(&self) -> bool {
        !self.matched
    }

    pub(crate) fn displayed_entry<'a>(&self, history: &'a InputHistory) -> Option<&'a str> {
        self.displayed.and_then(|age| history.entry_age(age))
    }

    pub(crate) fn highlight(&self) -> Option<Range<usize>> {
        self.highlight.clone()
    }

    pub(crate) fn push(&mut self, ch: char, history: &InputHistory) {
        self.query.push(ch);
        self.recompute(history);
    }

    pub(crate) fn push_str(&mut self, text: &str, history: &InputHistory) {
        let mut changed = false;
        for ch in text.chars().filter(|ch| !ch.is_control()) {
            self.query.push(ch);
            changed = true;
        }
        if changed {
            self.recompute(history);
        }
    }

    pub(crate) fn backspace(&mut self, history: &InputHistory) {
        let Some((index, _)) = self.query.grapheme_indices(true).next_back() else {
            return;
        };
        self.query.truncate(index);
        self.recompute(history);
    }

    /// Step to the next older match, staying on the current one at the oldest.
    pub(crate) fn older(&mut self, history: &InputHistory) {
        if !self.matched {
            return;
        }
        let Some(current) = self.displayed else {
            return;
        };
        for age in (current + 1)..history.len() {
            if let Some(entry) = history.entry_age(age)
                && let Some(span) = match_span(entry, &self.query)
            {
                self.displayed = Some(age);
                self.highlight = Some(span);
                return;
            }
        }
    }

    /// Find the newest entry matching the query, keeping the last displayed
    /// entry when the query fails.
    fn recompute(&mut self, history: &InputHistory) {
        for age in 0..history.len() {
            if let Some(entry) = history.entry_age(age)
                && let Some(span) = match_span(entry, &self.query)
            {
                self.displayed = Some(age);
                self.matched = true;
                self.highlight = Some(span);
                return;
            }
        }
        self.matched = false;
        self.highlight = None;
    }
}

/// Case-insensitive substring match returning a byte range in the original text.
fn match_span(text: &str, query: &str) -> Option<Range<usize>> {
    if query.is_empty() {
        return Some(0..0);
    }
    if text.is_ascii() && query.is_ascii() {
        let needle = query.as_bytes();
        if needle.len() > text.len() {
            return None;
        }
        let haystack = text.as_bytes();
        return haystack
            .windows(needle.len())
            .position(|window| {
                window
                    .iter()
                    .zip(needle)
                    .all(|(left, right)| left.eq_ignore_ascii_case(right))
            })
            .map(|start| start..start + needle.len());
    }

    let needle = query.to_lowercase();
    if needle.is_empty() {
        return Some(0..0);
    }
    let mut haystack = String::with_capacity(text.len());
    let mut boundaries = Vec::with_capacity(text.len() + 1);
    boundaries.push(0);
    for (index, ch) in text.char_indices() {
        let before = haystack.len();
        haystack.extend(ch.to_lowercase());
        let end = index + ch.len_utf8();
        for _ in before..haystack.len() {
            boundaries.push(end);
        }
    }
    let start = haystack.find(&needle)?;
    Some(boundaries[start]..boundaries[start + needle.len()])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_span_is_case_insensitive_and_maps_unicode() {
        assert_eq!(match_span("Hello World", "lo w"), Some(3..7));
        assert_eq!(match_span("look", ""), Some(0..0));
        assert_eq!(match_span("look", "zzz"), None);
        assert_eq!(match_span("ÄBC", "äb"), Some(0..3));
        assert_eq!(match_span("İstanbul", "i"), Some(0..2));
    }
}
