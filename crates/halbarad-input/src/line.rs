//! Parsed input lines and compound splitting.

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

/// Split a compound input line into trimmed, non-empty command fragments.
pub fn split_compound_input(line: &str, delimiter: char) -> Vec<String> {
    if !line.contains(delimiter) {
        return vec![line.to_owned()];
    }
    line.split(delimiter)
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compound_input_splits_trimmed_nonempty_segments() {
        assert_eq!(
            split_compound_input("look; score ; ;say hi", ';'),
            ["look", "score", "say hi"]
        );
        assert_eq!(split_compound_input("say hi", ';'), ["say hi"]);
        assert!(split_compound_input(" ; ", ';').is_empty());
    }
}
