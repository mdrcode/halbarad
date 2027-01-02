//! Core, MUD-agnostic AI building blocks.
//!
//! MUD profiles supply rubric text and policy semantics. This crate owns
//! generic projection, importance values, and the eventual context/batching
//! and backend contract.

mod batch;
mod disposition;
mod eval;
mod importance;
mod projection;

pub use batch::{ClassificationBatch, LabeledLine, parse_labels};
pub use disposition::PhialDisposition;
pub use eval::{ClassStats, EvaluationReport};
pub use importance::Importance;
pub use projection::{
    PROJECTION_VERSION, ProjectedAnnotation, ProjectedLine, Projection, ProjectionConfig,
    ProjectionMode,
};
