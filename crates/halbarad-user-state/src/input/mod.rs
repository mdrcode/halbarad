mod operations;

#[cfg(any(test, feature = "test-support"))]
pub(crate) use operations::stored_submitted_lines;
pub(crate) use operations::{recent_raw_history, record_submitted_line};

pub(crate) const DEFAULT_MAX_EXPANSIONS_PER_SUBMISSION: usize = 128;
pub(crate) const DEFAULT_MAX_LINE_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug)]
pub(crate) struct InputLimits {
    pub max_expansions_per_submission: usize,
    pub max_line_bytes: usize,
}

/// One stored raw input-history entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub raw_input: String,
    pub recalled_history: bool,
    pub repeat_count: u32,
    pub recorded_at: i64,
}

/// One effective outbound line attributed to a fragment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmittedLineExpansion {
    pub expanded_input: String,
}

/// One fragment of a submitted line and its attributable expansions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmittedLineFragment {
    pub fragment: String,
    pub repeat_count: u32,
    pub expansions: Vec<SubmittedLineExpansion>,
}

/// One stored submitted line with its ordered fragments and expansions.
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmissionWithExpansions {
    pub id: i64,
    pub raw_input: String,
    pub recalled_history: bool,
    pub repeat_count: u32,
    pub recorded_at: i64,
    pub fragments: Vec<SubmittedLineFragment>,
}
