//! Core, MUD-agnostic Sam building blocks.
//!
//! MUD profiles supply rubric text and policy semantics. This crate owns
//! generic projection, importance values, and the eventual context/batching
//! and backend contract.

mod importance;
mod projection;

pub use importance::{
    IMPORTANCE_ANNOTATION_KIND, Importance, importance_annotation, parse_importance_annotation,
};
pub use projection::{
    PROJECTION_VERSION, ProjectedAnnotation, ProjectedLine, Projection, ProjectionConfig,
    ProjectionMode,
};
