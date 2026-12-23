/// Submitted-input history layered as live session entries above restored entries.
///
/// Live entries are recorded synchronously as the user submits input. Restored
/// entries are the older persisted snapshot for the current context and may
/// arrive asynchronously. Each layer has a single writer, so restoring history
/// never merges with or mutates live entries; it fills in below them.
#[derive(Debug, Default)]
pub struct InputHistory {
    restored: Vec<String>,
    live: Vec<String>,
    /// Distance from the newest entry: 0 is newest.
    age: Option<usize>,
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
        if self.newest() == Some(entry) {
            return;
        }
        self.live.push(entry.to_owned());
    }

    /// Restore older persisted entries below the live session layer.
    ///
    /// Consecutive duplicates are collapsed within the snapshot, and a boundary
    /// duplicate against the oldest live entry is dropped. Navigation is keyed
    /// by age from newest, so adding older entries does not shift it.
    pub fn restore_entries(&mut self, entries: impl IntoIterator<Item = String>) {
        let mut restored = Vec::new();
        for entry in entries {
            if entry.is_empty() || restored.last() == Some(&entry) {
                continue;
            }
            restored.push(entry);
        }
        if let Some(first_live) = self.live.first()
            && restored.last() == Some(first_live)
        {
            restored.pop();
        }
        self.restored = restored;
        if self.age.is_some_and(|age| age >= self.len()) {
            self.reset_navigation();
        }
    }

    /// Clear both layers and any navigation state.
    pub fn clear(&mut self) {
        self.restored.clear();
        self.live.clear();
        self.reset_navigation();
    }

    /// Recall the previous entry. The first call saves `current` as a draft.
    pub fn previous_entry(&mut self, current: &str) -> Option<String> {
        let len = self.len();
        if len == 0 {
            return None;
        }
        let age = match self.age {
            None => {
                self.draft = Some(current.to_owned());
                0
            }
            Some(age) => (age + 1).min(len - 1),
        };
        self.age = Some(age);
        self.entry_age(age).map(str::to_owned)
    }

    /// Move to the next entry, then back to the saved draft.
    pub fn next_entry(&mut self) -> Option<String> {
        let age = self.age?;
        if age == 0 {
            self.age = None;
            return self.draft.take();
        }
        let next = age - 1;
        self.age = Some(next);
        self.entry_age(next).map(str::to_owned)
    }

    pub fn reset_navigation(&mut self) {
        self.age = None;
        self.draft = None;
    }

    pub fn is_navigating(&self) -> bool {
        self.age.is_some()
    }

    /// Entries in chronological order: restored oldest→newest, then live oldest→newest.
    pub fn entries(&self) -> impl Iterator<Item = &str> {
        self.restored
            .iter()
            .chain(self.live.iter())
            .map(String::as_str)
    }

    /// Entry at `age` from newest (0 = newest live entry, then older).
    pub(crate) fn entry_age(&self, age: usize) -> Option<&str> {
        if age < self.live.len() {
            return self.live.get(self.live.len() - 1 - age).map(String::as_str);
        }
        let restored_age = age - self.live.len();
        self.restored
            .len()
            .checked_sub(restored_age + 1)
            .and_then(|index| self.restored.get(index))
            .map(String::as_str)
    }

    fn newest(&self) -> Option<&str> {
        self.live
            .last()
            .or_else(|| self.restored.last())
            .map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.restored.len() + self.live.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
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
    fn restoring_entries_fills_below_live_history() {
        let mut history = InputHistory::new();
        history.record("live-one");
        history.record("live-two");

        history.restore_entries(["old-one".to_owned(), "old-two".to_owned()]);

        assert_eq!(
            history.entries().collect::<Vec<_>>(),
            ["old-one", "old-two", "live-one", "live-two"]
        );
        assert_eq!(history.previous_entry("draft").as_deref(), Some("live-two"));
        assert_eq!(history.previous_entry("").as_deref(), Some("live-one"));
        assert_eq!(history.previous_entry("").as_deref(), Some("old-two"));
        assert_eq!(history.previous_entry("").as_deref(), Some("old-one"));
        assert_eq!(history.previous_entry("").as_deref(), Some("old-one"));
    }

    #[test]
    fn restoring_entries_preserves_active_navigation_age() {
        let mut history = InputHistory::new();
        history.record("one");
        history.record("two");
        assert_eq!(history.previous_entry("draft").as_deref(), Some("two"));

        history.restore_entries(["zero".to_owned()]);

        assert!(history.is_navigating());
        assert_eq!(history.previous_entry("").as_deref(), Some("one"));
        assert_eq!(history.previous_entry("").as_deref(), Some("zero"));
        assert_eq!(history.next_entry().as_deref(), Some("one"));
    }

    #[test]
    fn restoring_entries_collapses_duplicates_and_boundary_overlap() {
        let mut history = InputHistory::new();
        history.record("old");
        history.record("fresh");

        history.restore_entries(["older", "older", "", "old", "old", "old"].map(str::to_owned));

        assert_eq!(
            history.entries().collect::<Vec<_>>(),
            ["older", "old", "fresh"]
        );
    }

    #[test]
    fn clearing_removes_both_layers_and_navigation() {
        let mut history = InputHistory::new();
        history.restore_entries(["old".to_owned()]);
        history.record("live");
        assert_eq!(history.previous_entry("draft").as_deref(), Some("live"));

        history.clear();

        assert!(history.is_empty());
        assert!(!history.is_navigating());
        assert_eq!(history.next_entry(), None);
        assert_eq!(history.previous_entry(""), None);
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
    fn recording_collapses_duplicate_against_restored_tail() {
        let mut history = InputHistory::new();
        history.restore_entries(["north".to_owned(), "south".to_owned()]);
        history.record("south");
        history.record("south");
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
}
