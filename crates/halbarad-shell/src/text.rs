//! Shared text-to-line conversion for the shell.

/// Split text into logical lines.
///
/// `\n` separates lines, and a trailing `\n` terminates the final line rather
/// than creating an extra blank line. Trailing `\r` characters are stripped
/// from each line. Empty text yields no lines.
pub(crate) fn split_lines(text: &str) -> Vec<&str> {
    text.split_terminator('\n')
        .map(|line| line.trim_end_matches('\r'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_text_payloads_into_complete_lines() {
        assert!(split_lines("").is_empty());
        assert_eq!(split_lines("alpha"), ["alpha"]);
        assert_eq!(split_lines("alpha\n"), ["alpha"]);
        assert_eq!(split_lines("alpha\r\n"), ["alpha"]);
        assert_eq!(split_lines("alpha\nbeta"), ["alpha", "beta"]);
        assert_eq!(split_lines("alpha\r\nbeta\r\n"), ["alpha", "beta"]);
        assert_eq!(split_lines("alpha\n\n"), ["alpha", ""]);
        assert_eq!(split_lines("alpha\r"), ["alpha"]);
        assert_eq!(split_lines("\n"), [""]);
        assert_eq!(split_lines("\n\n"), ["", ""]);
    }
}
