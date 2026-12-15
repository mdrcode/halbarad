/// Submitted-input history with a preserved draft.
#[derive(Debug, Default)]
pub struct InputHistory {
    entries: Vec<String>,
    index: Option<usize>,
    draft: Option<String>,
}

impl InputHistory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, entry: &str) {
        if entry.is_empty() {
            return;
        }
        self.entries.push(entry.to_owned());
        self.reset_navigation();
    }

    /// Replace all persisted entries, resetting navigation but not the composer.
    pub fn replace_entries(&mut self, entries: impl IntoIterator<Item = String>) {
        self.entries = entries
            .into_iter()
            .filter(|entry| !entry.is_empty())
            .collect();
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

    pub fn entries(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(String::as_str)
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
}
