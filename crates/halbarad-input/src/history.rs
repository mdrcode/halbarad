/// Submitted-input history with a preserved draft.
#[derive(Debug, Default)]
pub struct InputHistory {
    entries: Vec<String>,
    index: Option<usize>,
    draft: Option<String>,
}

#[derive(Debug)]
pub(crate) struct NavigationSnapshot {
    entry: String,
    index: usize,
    len: usize,
    draft: Option<String>,
}

impl InputHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a submitted line, collapsing consecutive duplicates.
    pub fn record(&mut self, entry: &str) {
        if entry.is_empty() {
            return;
        }
        self.reset_navigation();
        if self.entries.last().is_some_and(|last| last == entry) {
            return;
        }
        self.entries.push(entry.to_owned());
    }

    /// Replace all persisted entries, collapsing consecutive duplicates and resetting navigation.
    pub fn replace_entries(&mut self, entries: impl IntoIterator<Item = String>) {
        let mut deduped = Vec::new();
        for entry in entries {
            if entry.is_empty() || deduped.last().is_some_and(|last| last == &entry) {
                continue;
            }
            deduped.push(entry);
        }
        self.entries = deduped;
        self.reset_navigation();
    }

    /// Recall the previous entry. The first call saves `current` as a draft.
    pub fn previous_entry(&mut self, current: &str) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }

        match self.index {
            None => {
                self.draft = Some(current.to_owned());
                self.index = Some(self.entries.len() - 1);
            }
            Some(0) => {}
            Some(index) => self.index = Some(index - 1),
        }

        self.index.map(|index| self.entries[index].clone())
    }

    /// Move to the next entry, then back to the saved draft.
    pub fn next_entry(&mut self) -> Option<String> {
        let index = self.index?;

        if index + 1 < self.entries.len() {
            self.index = Some(index + 1);
            return Some(self.entries[index + 1].clone());
        }

        self.index = None;
        self.draft.take()
    }

    pub fn reset_navigation(&mut self) {
        self.index = None;
        self.draft = None;
    }

    pub fn is_navigating(&self) -> bool {
        self.index.is_some()
    }

    pub(crate) fn navigation_snapshot(&self) -> Option<NavigationSnapshot> {
        let index = self.index?;
        Some(NavigationSnapshot {
            entry: self.entries.get(index)?.clone(),
            index,
            len: self.entries.len(),
            draft: self.draft.clone(),
        })
    }

    pub(crate) fn restore_navigation(&mut self, snapshot: NavigationSnapshot) -> bool {
        let NavigationSnapshot {
            entry,
            index,
            len,
            draft,
        } = snapshot;
        let expected = self.entries.len().saturating_sub(len).saturating_add(index);
        let selected = if self.entries.get(expected) == Some(&entry) {
            Some(expected)
        } else {
            self.entries
                .iter()
                .enumerate()
                .filter(|(_, candidate)| *candidate == &entry)
                .min_by_key(|(candidate_index, _)| (*candidate_index).abs_diff(expected))
                .map(|(candidate_index, _)| candidate_index)
        };
        let Some(selected) = selected else {
            return false;
        };
        self.index = Some(selected);
        self.draft = draft;
        true
    }

    pub fn entries(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(String::as_str)
    }

    pub(crate) fn entry(&self, index: usize) -> Option<&str> {
        self.entries.get(index).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recalls_entries_and_draft() {
        let mut history = InputHistory::new();
        history.record("one");
        history.record("two");

        assert_eq!(history.previous_entry("draft").as_deref(), Some("two"));
        assert_eq!(history.previous_entry("").as_deref(), Some("one"));
        assert_eq!(history.previous_entry("").as_deref(), Some("one"));
        assert_eq!(history.next_entry().as_deref(), Some("two"));
        assert_eq!(history.next_entry().as_deref(), Some("draft"));
        assert_eq!(history.next_entry(), None);
    }

    #[test]
    fn reports_navigation_state() {
        let mut history = InputHistory::new();
        history.record("one");
        assert!(!history.is_navigating());
        let _ = history.previous_entry("draft");
        assert!(history.is_navigating());
        assert_eq!(history.next_entry().as_deref(), Some("draft"));
        assert!(!history.is_navigating());
    }

    #[test]
    fn recording_resets_navigation() {
        let mut history = InputHistory::new();
        history.record("one");
        assert_eq!(history.previous_entry("draft").as_deref(), Some("one"));

        history.record("two");
        assert_eq!(history.next_entry(), None);
        assert_eq!(history.previous_entry("").as_deref(), Some("two"));
        assert_eq!(history.len(), 2);
    }

    #[test]
    fn replacing_entries_resets_navigation_without_a_draft() {
        let mut history = InputHistory::new();
        history.record("old");
        assert_eq!(history.previous_entry("draft").as_deref(), Some("old"));

        history.replace_entries(["first".to_owned(), String::new(), "second".to_owned()]);
        assert_eq!(history.entries().collect::<Vec<_>>(), ["first", "second"]);
        assert!(!history.is_navigating());
        assert_eq!(history.next_entry(), None);
        assert_eq!(history.previous_entry("").as_deref(), Some("second"));
        assert_eq!(history.next_entry().as_deref(), Some(""));
    }

    #[test]
    fn recording_collapses_only_consecutive_duplicates() {
        let mut history = InputHistory::new();
        history.record("north");
        history.record("north");
        history.record("south");
        history.record("north");
        history.record("north");
        history.record("north");

        assert_eq!(
            history.entries().collect::<Vec<_>>(),
            ["north", "south", "north"]
        );
    }

    #[test]
    fn duplicate_submission_resets_navigation() {
        let mut history = InputHistory::new();
        history.record("north");
        history.record("south");
        assert_eq!(history.previous_entry("draft").as_deref(), Some("south"));

        history.record("south");
        assert!(!history.is_navigating());
        assert_eq!(history.entries().collect::<Vec<_>>(), ["north", "south"]);
    }

    #[test]
    fn replacing_entries_collapses_consecutive_duplicates() {
        let mut history = InputHistory::new();
        history.replace_entries(["a", "a", "", "a", "b", "a", "a", "b"].map(str::to_owned));

        assert_eq!(history.entries().collect::<Vec<_>>(), ["a", "b", "a", "b"]);
    }
}
