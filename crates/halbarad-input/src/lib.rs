//! Editable input state, history, word completion, submitted input, and text measurement.

mod completion;
mod composer;
mod history;
mod line;
mod model;
mod search;
mod syntax;
mod text;

pub use completion::{
    Completer, Completion, CompletionCandidate, CompletionConfig, CompletionHint,
    CompletionRequest, CompletionScope,
};
pub use composer::{Composer, ComposerView};
pub use history::InputHistory;
pub use line::{InputLine, InputLineFragment};
pub use model::{CompletionPreviewConfig, InputModel};
pub use syntax::InputSyntax;
pub use text::{display_width, right_align, truncate_to_bytes, truncate_to_width, wrap_to_width};

/// Cursor position relative to a rendered live region.
///
/// `row` is zero-based within the wrapped region; `col` is a display-cell
/// offset from the start of that row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveCursor {
    pub row: u16,
    pub col: u16,
}
