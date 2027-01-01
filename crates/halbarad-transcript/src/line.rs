use std::time::{SystemTime, UNIX_EPOCH};

use crate::annotation::Annotation;

/// Monotonic identity assigned to a line when it binds to a transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LineId(pub(crate) u64);

impl LineId {
    /// Raw monotonic identifier.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Wall-clock binding timestamp in milliseconds since the Unix epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(u64);

impl Timestamp {
    /// Construct a timestamp from Unix epoch milliseconds.
    pub const fn from_unix_millis(millis: u64) -> Self {
        Self(millis)
    }

    /// Current wall-clock timestamp.
    pub fn now() -> Self {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        Self(millis)
    }

    /// Milliseconds since the Unix epoch.
    pub const fn unix_millis(self) -> u64 {
        self.0
    }
}

/// Severity for a player-facing notice line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

/// Semantic origin of a committed transcript line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    ServerOutput,
    ServerPromptEcho,
    UserInput,
    ScriptOutput,
    ClientNotice { level: NoticeLevel },
    ClientBanner,
}

/// One logical line of committed transcript history.
///
/// Unbound lines have no ID or timestamp. Binding assigns both together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptLine {
    id: Option<LineId>,
    timestamp: Option<Timestamp>,
    text: String,
    blank: bool,
    kind: LineKind,
    annotations: Vec<Annotation>,
}

impl TranscriptLine {
    /// Create an unbound logical line.
    pub fn new(text: impl Into<String>, kind: LineKind) -> Self {
        let text = text.into();
        let blank = halbarad_text::is_visually_blank(&text);
        Self {
            id: None,
            timestamp: None,
            text,
            blank,
            kind,
            annotations: Vec::new(),
        }
    }

    /// Bound line ID, or `None` before commitment.
    pub fn id(&self) -> Option<LineId> {
        self.id
    }

    /// Binding timestamp, or `None` before commitment.
    pub fn timestamp(&self) -> Option<Timestamp> {
        self.timestamp
    }

    /// Stored line text, including SGR/OSC sequences.
    ///
    /// Annotation presentation hints are not materialized into this text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the stored text has no visible content after stripping
    /// terminal controls and trimming whitespace.
    pub fn is_blank(&self) -> bool {
        self.blank
    }

    /// Semantic line origin.
    pub fn kind(&self) -> LineKind {
        self.kind
    }

    /// Structured annotations attached to this line.
    pub fn annotations(&self) -> &[Annotation] {
        &self.annotations
    }

    /// Attach a collection of annotations to an unbound line.
    pub fn with_annotations(mut self, annotations: Vec<Annotation>) -> Self {
        self.annotations = annotations;
        self
    }

    /// Attach one annotation to an unbound line.
    pub fn with_annotation(mut self, annotation: Annotation) -> Self {
        self.annotations.push(annotation);
        self
    }

    pub(crate) fn bind(&mut self, id: LineId, timestamp: Timestamp) {
        self.id = Some(id);
        self.timestamp = Some(timestamp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_visual_blankness_at_construction() {
        let blank = TranscriptLine::new("", LineKind::ServerOutput);
        assert!(blank.is_blank());

        let styled_blank = TranscriptLine::new("\x1b[31m\x1b[0m \t", LineKind::ServerOutput);
        assert!(styled_blank.is_blank());
        assert!(
            styled_blank
                .clone()
                .with_annotation(Annotation {
                    kind: "test".to_owned(),
                    text: None,
                    value: None,
                    render: None,
                })
                .is_blank()
        );

        let visible = TranscriptLine::new("\x1b[31mhello\x1b[0m", LineKind::ServerOutput);
        assert!(!visible.is_blank());
    }
}
