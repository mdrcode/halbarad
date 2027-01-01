//! Core, MUD-agnostic Sam building blocks.
//!
//! MUD profiles supply rubric text and policy semantics. This crate owns
//! generic projection, importance values, and the eventual context/batching
//! and backend contract.

mod batch;
mod eval;
mod importance;
mod projection;
mod protection;

pub use batch::{ClassificationBatch, LabeledLine, parse_labels};
pub use eval::{ClassStats, EvaluationReport};
pub use importance::{
    IMPORTANCE_ANNOTATION_KIND, Importance, importance_annotation, parse_importance_annotation,
};
pub use projection::{
    PROJECTION_VERSION, ProjectedAnnotation, ProjectedLine, Projection, ProjectionConfig,
    ProjectionMode,
};
pub use protection::{is_protected_line, preclassified_importance, should_classify_line};
