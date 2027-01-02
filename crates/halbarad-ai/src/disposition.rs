use halbarad_transcript::{LineKind, TranscriptLine};

/// Generic pre-model routing decision for Phial.
///
/// In the current phase this depends only on `LineKind` and `is_blank()`;
/// profile/script annotations are deferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhialDisposition {
    Exclude,
    ContextOnly,
    NeedsModel,
}

impl PhialDisposition {
    pub fn from_line(line: &TranscriptLine) -> Self {
        if line.is_blank() {
            return Self::Exclude;
        }
        match line.kind() {
            LineKind::ServerOutput => Self::NeedsModel,
            LineKind::ClientNotice { .. } | LineKind::ClientBanner => Self::Exclude,
            LineKind::ServerPromptEcho | LineKind::UserInput | LineKind::ScriptOutput => {
                Self::ContextOnly
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_transcript::NoticeLevel;

    #[test]
    fn routes_non_blank_server_output_to_model() {
        let line = TranscriptLine::new("A goblin arrives.", LineKind::ServerOutput);
        assert_eq!(
            PhialDisposition::from_line(&line),
            PhialDisposition::NeedsModel
        );
    }

    #[test]
    fn blankness_is_checked_before_kind() {
        for kind in [
            LineKind::ServerOutput,
            LineKind::UserInput,
            LineKind::ServerPromptEcho,
            LineKind::ScriptOutput,
            LineKind::ClientNotice {
                level: NoticeLevel::Error,
            },
            LineKind::ClientBanner,
        ] {
            let line = TranscriptLine::new("\x1b[31m\x1b[0m \t", kind);
            assert_eq!(
                PhialDisposition::from_line(&line),
                PhialDisposition::Exclude,
                "{kind:?}"
            );
        }
    }

    #[test]
    fn routes_kinds() {
        let cases = [
            (LineKind::ServerOutput, PhialDisposition::NeedsModel),
            (LineKind::UserInput, PhialDisposition::ContextOnly),
            (LineKind::ServerPromptEcho, PhialDisposition::ContextOnly),
            (LineKind::ScriptOutput, PhialDisposition::ContextOnly),
            (
                LineKind::ClientNotice {
                    level: NoticeLevel::Info,
                },
                PhialDisposition::Exclude,
            ),
            (LineKind::ClientBanner, PhialDisposition::Exclude),
        ];
        for (kind, expected) in cases {
            let line = TranscriptLine::new("visible", kind);
            assert_eq!(PhialDisposition::from_line(&line), expected, "{kind:?}");
        }
    }
}
