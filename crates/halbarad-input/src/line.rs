//! Parsed input lines.

/// One trimmed fragment of a parsed input line and its repeat multiplicity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputLineFragment {
    pub fragment: String,
    pub repeat_count: u32,
}

/// One parsed non-empty input line captured from the shell composer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputLine {
    pub raw_input: String,
    pub recalled_history: bool,
    pub repeat_count: u32,
    pub fragments: Vec<InputLineFragment>,
}
