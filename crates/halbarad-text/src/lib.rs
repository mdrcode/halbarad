//! Shared text measurement, wrapping, line splitting, and ANSI primitives.

pub mod ansi;
mod text;

pub use text::{
    char_width, display_width, grapheme_count, graphemes, split_lines, truncate_to_bytes,
    truncate_to_width, wrap_to_width,
};
