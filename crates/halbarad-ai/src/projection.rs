use halbarad_text::ansi;
use halbarad_transcript::{Annotation, AnnotationValue, LineId, LineKind, TranscriptLine};

/// Version of the generic projection transform.
///
/// Include this in any cached-prefix key; changing normalization invalidates
/// previously cached model context.
pub const PROJECTION_VERSION: &str = "1";

/// How a transcript line should be projected for model use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectionMode {
    /// Minimal normalization for lines being classified.
    Target,
    /// Deterministic whitespace compaction for recent context lines.
    Context,
}

/// Options controlling what a projection includes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectionConfig {
    /// Include semantic annotations in the projected line.
    ///
    /// Presentation-only render hints are never projected.
    pub include_annotations: bool,
}

impl Default for ProjectionConfig {
    fn default() -> Self {
        Self {
            include_annotations: true,
        }
    }
}

/// Semantic annotation projected for model context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedAnnotation {
    pub kind: String,
    pub value: Option<String>,
    pub text: Option<String>,
}

/// One transcript line projected into model-facing form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedLine {
    pub id: Option<LineId>,
    pub kind: LineKind,
    pub text: String,
    pub annotations: Vec<ProjectedAnnotation>,
}

/// Pure, deterministic projector from transcript lines to model input.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Projection {
    config: ProjectionConfig,
}

impl Projection {
    /// Version identifier for this projection transform.
    pub const VERSION: &'static str = PROJECTION_VERSION;

    /// Create a projection with default options.
    pub fn new() -> Self {
        Self::with_config(ProjectionConfig::default())
    }

    /// Create a projection with explicit options.
    pub fn with_config(config: ProjectionConfig) -> Self {
        Self { config }
    }

    /// Project one transcript line without mutating it.
    pub fn project(&self, line: &TranscriptLine, mode: ProjectionMode) -> ProjectedLine {
        let plain = strip_controls_and_normalize_endings(line.text());
        let text = match mode {
            ProjectionMode::Target => plain.trim().to_owned(),
            ProjectionMode::Context => plain.split_whitespace().collect::<Vec<_>>().join(" "),
        };
        let annotations = if self.config.include_annotations {
            line.annotations().iter().map(project_annotation).collect()
        } else {
            Vec::new()
        };
        ProjectedLine {
            id: line.id(),
            kind: line.kind(),
            text,
            annotations,
        }
    }
}

fn strip_controls_and_normalize_endings(text: &str) -> String {
    let (plain, _) = ansi::strip(text);
    plain.replace("\r\n", "\n").replace('\r', "\n")
}

fn project_annotation(annotation: &Annotation) -> ProjectedAnnotation {
    ProjectedAnnotation {
        kind: annotation.kind.clone(),
        value: annotation.value.as_ref().map(format_value),
        text: annotation.text.clone(),
    }
}

fn format_value(value: &AnnotationValue) -> String {
    match value {
        AnnotationValue::Number(number) => number.as_str().to_owned(),
        AnnotationValue::String(text) => text.clone(),
        AnnotationValue::Bool(value) => value.to_string(),
        AnnotationValue::Null => "null".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_transcript::{AnnotationNumber, AnnotationRender, Timestamp, Transcript};

    #[test]
    fn target_projection_is_minimal_and_keeps_kind_and_id() {
        let mut transcript = Transcript::new(10).unwrap();
        transcript
            .push_at(
                TranscriptLine::new("\x1b[31m  Hello\t world  \x1b[0m\r\n", LineKind::UserInput),
                Timestamp::from_unix_millis(0),
            )
            .unwrap();
        let line = transcript.lines().next().unwrap();

        let projected = Projection::new().project(line, ProjectionMode::Target);

        assert_eq!(projected.id, line.id());
        assert_eq!(projected.kind, LineKind::UserInput);
        assert_eq!(projected.text, "Hello\t world");
        assert!(projected.annotations.is_empty());
    }

    #[test]
    fn context_projection_compacts_whitespace_and_blank_lines() {
        let projection = Projection::new();
        let line = TranscriptLine::new(
            "\x1b[31m  Hello\t\nworld   again \x1b[0m",
            LineKind::ServerOutput,
        );
        let projected = projection.project(&line, ProjectionMode::Context);
        assert_eq!(projected.text, "Hello world again");

        let blank = TranscriptLine::new("\x1b[31m\x1b[0m \t", LineKind::ServerOutput);
        assert_eq!(projection.project(&blank, ProjectionMode::Context).text, "");
        assert_eq!(projection.project(&blank, ProjectionMode::Target).text, "");
    }

    #[test]
    fn projects_semantic_annotations_but_not_render_hints() {
        let line =
            TranscriptLine::new("A goblin dies.", LineKind::ServerOutput).with_annotations(vec![
                Annotation {
                    kind: "mume.room_id".to_owned(),
                    text: None,
                    value: Some(AnnotationValue::Number(AnnotationNumber::from_i64(1234))),
                    render: None,
                },
                Annotation {
                    kind: "mume.trophy".to_owned(),
                    text: Some("a goblin".to_owned()),
                    value: Some(AnnotationValue::Number(AnnotationNumber::from_i64(15))),
                    render: Some(AnnotationRender {
                        format: "callout".to_owned(),
                        text: Some("15 XP".to_owned()),
                        value: None,
                    }),
                },
            ]);

        let projected = Projection::new().project(&line, ProjectionMode::Target);
        assert_eq!(
            projected.annotations,
            vec![
                ProjectedAnnotation {
                    kind: "mume.room_id".to_owned(),
                    value: Some("1234".to_owned()),
                    text: None,
                },
                ProjectedAnnotation {
                    kind: "mume.trophy".to_owned(),
                    value: Some("15".to_owned()),
                    text: Some("a goblin".to_owned()),
                },
            ]
        );

        let without_annotations = Projection::with_config(ProjectionConfig {
            include_annotations: false,
        })
        .project(&line, ProjectionMode::Target);
        assert!(without_annotations.annotations.is_empty());
    }

    #[test]
    fn projection_version_is_stable() {
        assert_eq!(Projection::VERSION, "1");
    }
}
