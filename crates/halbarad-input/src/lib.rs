//! Editable input state, history, completion, submitted input, and text measurement.

mod completion;
mod composer;
mod history;
mod line;
mod model;
mod search;
mod text;

pub use completion::Completion;
pub use composer::{Composer, ComposerView};
pub use history::InputHistory;
pub use line::{InputLine, InputLineFragment, split_compound_input};
pub use model::InputModel;
pub use text::{display_width, right_align, truncate_to_width, wrap_to_width};

/// Cursor position relative to a rendered live region.
///
/// `row` is zero-based within the wrapped region. `col` is a display-cell
/// offset from the start of that row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveCursor {
    pub row: u16,
    pub col: u16,
}
