use halbarad_shell::ShellSubmission;
use halbarad_user_state::{InputExpansion, InputFragment, SubmissionRecord};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FragmentDraft {
    fragment: String,
    repeat_count: u32,
    expansions: Vec<String>,
}

/// In-memory submission captured while the app dispatches and flushes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SubmissionDraft {
    raw_input: String,
    recalled_history: bool,
    repeat_count: u32,
    fragments: Vec<FragmentDraft>,
}

impl SubmissionDraft {
    pub(super) fn from_shell(submission: ShellSubmission) -> Self {
        Self {
            raw_input: submission.raw_input,
            recalled_history: submission.recalled_history,
            repeat_count: submission.repeat_count,
            fragments: submission
                .fragments
                .into_iter()
                .map(|fragment| FragmentDraft {
                    fragment: fragment.fragment,
                    repeat_count: fragment.repeat_count,
                    expansions: Vec::new(),
                })
                .collect(),
        }
    }

    pub(super) fn fragment_count(&self) -> usize {
        self.fragments.len()
    }

    pub(super) fn fragment_text(&self, index: usize) -> &str {
        &self.fragments[index].fragment
    }

    pub(super) fn set_expansions(&mut self, index: usize, expansions: Vec<String>) {
        self.fragments[index].expansions = expansions;
    }

    pub(super) fn into_record(self, include_expansions: bool) -> SubmissionRecord {
        SubmissionRecord {
            raw_input: self.raw_input,
            recalled_history: self.recalled_history,
            repeat_count: self.repeat_count,
            fragments: self
                .fragments
                .into_iter()
                .map(|fragment| InputFragment {
                    fragment: fragment.fragment,
                    repeat_count: fragment.repeat_count,
                    expansions: if include_expansions {
                        fragment
                            .expansions
                            .into_iter()
                            .map(|expanded_input| InputExpansion { expanded_input })
                            .collect()
                    } else {
                        Vec::new()
                    },
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_shell::ShellFragment;

    #[test]
    fn draft_keeps_expansions_only_when_flushed() {
        let submission = ShellSubmission {
            raw_input: "shoot".to_owned(),
            recalled_history: true,
            repeat_count: 1,
            fragments: vec![ShellFragment {
                fragment: "shoot".to_owned(),
                repeat_count: 1,
            }],
        };
        let mut draft = SubmissionDraft::from_shell(submission);
        draft.set_expansions(0, vec!["shoot bear".to_owned(), "look".to_owned()]);

        let flushed = draft.clone().into_record(true);
        assert_eq!(flushed.fragments[0].expansions.len(), 2);
        assert_eq!(
            flushed.fragments[0].expansions[0].expanded_input,
            "shoot bear"
        );
        assert!(flushed.recalled_history);

        let short_circuited = draft.into_record(false);
        assert!(short_circuited.fragments[0].expansions.is_empty());
        assert_eq!(short_circuited.fragments[0].fragment, "shoot");
    }
}
