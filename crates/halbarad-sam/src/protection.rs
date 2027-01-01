use halbarad_transcript::{LineKind, TranscriptLine};

use crate::{Importance, parse_importance_annotation};

/// Return the last valid `sam.importance` annotation on a line, if any.
pub fn preclassified_importance(line: &TranscriptLine) -> Option<Importance> {
    line.annotations()
        .iter()
        .rev()
        .find_map(parse_importance_annotation)
}

/// Whether the generic core must preserve this line without model folding.
///
/// Non-`ServerOutput` lines are protected by their `LineKind`, and a valid
/// critical `sam.importance` annotation is an explicit hard allowlist.
pub fn is_protected_line(line: &TranscriptLine) -> bool {
    !matches!(line.kind(), LineKind::ServerOutput)
        || preclassified_importance(line) == Some(Importance::Critical)
}

/// Whether this line is a candidate for model classification.
///
/// Protected kinds, blank lines, and lines already carrying a valid
/// `sam.importance` annotation are skipped.
pub fn should_classify_line(line: &TranscriptLine) -> bool {
    line.kind() == LineKind::ServerOutput
        && !line.is_blank()
        && preclassified_importance(line).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::importance_annotation;
    use halbarad_transcript::{
        Annotation, AnnotationNumber, AnnotationValue, LineKind, TranscriptLine,
    };

    #[test]
    fn selects_only_unscored_server_output() {
        let plain = TranscriptLine::new("A goblin dies.", LineKind::ServerOutput);
        assert!(should_classify_line(&plain));
        assert!(!is_protected_line(&plain));

        let blank = TranscriptLine::new("\x1b[31m\x1b[0m \t", LineKind::ServerOutput);
        assert!(!should_classify_line(&blank));
        assert!(!is_protected_line(&blank));

        for kind in [
            LineKind::UserInput,
            LineKind::ServerPromptEcho,
            LineKind::ScriptOutput,
            LineKind::ClientNotice {
                level: halbarad_transcript::NoticeLevel::Error,
            },
            LineKind::ClientBanner,
        ] {
            let line = TranscriptLine::new("protected", kind);
            assert!(is_protected_line(&line), "kind {kind:?}");
            assert!(!should_classify_line(&line), "kind {kind:?}");
        }
    }

    #[test]
    fn skips_existing_valid_scores_and_protects_critical_scores() {
        let relevant = TranscriptLine::new("hello", LineKind::ServerOutput)
            .with_annotation(importance_annotation(Importance::Relevant));
        assert!(!should_classify_line(&relevant));
        assert!(!is_protected_line(&relevant));

        let critical = TranscriptLine::new("a tell", LineKind::ServerOutput)
            .with_annotation(importance_annotation(Importance::Critical));
        assert!(!should_classify_line(&critical));
        assert!(is_protected_line(&critical));
    }

    #[test]
    fn uses_last_valid_importance_and_ignores_invalid_values() {
        let invalid =
            TranscriptLine::new("hello", LineKind::ServerOutput).with_annotation(Annotation {
                kind: crate::IMPORTANCE_ANNOTATION_KIND.to_owned(),
                text: None,
                value: Some(AnnotationValue::Number(AnnotationNumber::from_i64(4))),
                render: None,
            });
        assert!(should_classify_line(&invalid));
        assert!(!is_protected_line(&invalid));

        let mixed = TranscriptLine::new("hello", LineKind::ServerOutput)
            .with_annotation(importance_annotation(Importance::Ignorable))
            .with_annotation(importance_annotation(Importance::Critical));
        assert_eq!(preclassified_importance(&mixed), Some(Importance::Critical));
        assert!(is_protected_line(&mixed));
        assert!(!should_classify_line(&mixed));
    }
}
