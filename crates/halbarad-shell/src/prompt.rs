use halbarad_connection::ServerPrompt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LivePrompt {
    pub(super) text: String,
    pub(super) generation: u64,
}

#[derive(Debug, Default)]
pub(super) struct PromptTracker {
    live: Option<LivePrompt>,
    committed: Option<u64>,
}

impl PromptTracker {
    pub(super) fn receive(&mut self, prompt: ServerPrompt) {
        if self.committed == Some(prompt.generation) {
            return;
        }
        self.live = Some(LivePrompt {
            text: prompt.text,
            generation: prompt.generation,
        });
    }

    pub(super) fn take(&mut self) -> Option<LivePrompt> {
        let prompt = self.live.take()?;
        self.committed = Some(prompt.generation);
        Some(prompt)
    }

    pub(super) fn is_committed(&self, generation: u64) -> bool {
        self.committed == Some(generation)
    }

    pub(super) fn restore(&mut self, prompt: LivePrompt) {
        self.live = Some(prompt);
    }

    pub(super) fn clear(&mut self) {
        self.live = None;
    }

    pub(super) fn reset(&mut self) {
        self.live = None;
        self.committed = None;
    }

    pub(super) fn text(&self) -> Option<&str> {
        self.live.as_ref().map(|prompt| prompt.text.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppresses_only_the_committed_generation() {
        let mut tracker = PromptTracker::default();
        let prompt = |generation| ServerPrompt {
            text: "HP: 100>".to_owned(),
            generation,
        };

        tracker.receive(prompt(4));
        assert_eq!(tracker.text(), Some("HP: 100>"));

        let live = tracker.take().unwrap();
        assert_eq!(live.generation, 4);
        assert!(tracker.is_committed(4));
        assert!(!tracker.is_committed(5));

        tracker.receive(prompt(4));
        assert_eq!(tracker.text(), None);

        tracker.receive(prompt(5));
        assert_eq!(tracker.text(), Some("HP: 100>"));
    }

    #[test]
    fn restore_puts_the_taken_prompt_back() {
        let mut tracker = PromptTracker::default();
        tracker.receive(ServerPrompt {
            text: "HP: 100>".to_owned(),
            generation: 4,
        });

        let prompt = tracker.take().unwrap();
        tracker.restore(prompt);

        assert_eq!(tracker.text(), Some("HP: 100>"));
        assert_eq!(tracker.take().unwrap().generation, 4);
    }
}
