//! Pure formatting for the live dock chrome.

use halbarad_input::{Completion, display_width};

pub(super) fn completion_line(completion: &Completion) -> String {
    let mut line = String::new();
    for (index, candidate) in completion.candidates().iter().enumerate() {
        if index > 0 {
            line.push_str("  ");
        }
        if index == completion.selected() {
            // Keep the muted carousel palette; underline only the selection.
            line.push_str("\x1b[4m");
            line.push_str(&candidate.text);
            line.push_str("\x1b[24m");
        } else {
            line.push_str(&candidate.text);
        }
    }
    line
}

pub(super) fn reverse_search_leader(query: &str, failed: bool) -> String {
    if failed {
        format!("(failed reverse-i-search) '{query}': ")
    } else {
        format!("(reverse-i-search) '{query}': ")
    }
}

pub(super) fn blank_leader(configured: bool, transcript_ends_blank: bool) -> bool {
    configured && !transcript_ends_blank
}

pub(super) fn is_blank_line(line: &str) -> bool {
    display_width(line) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_selection_is_underlined() {
        let mut input = halbarad_input::InputModel::new();
        let syntax = halbarad_input::InputSyntax::new(';');
        input.record_history("loot", &syntax);
        input.record_history("look", &syntax);
        input.set_text("loo");
        input.refresh_preview(
            &syntax,
            halbarad_input::CompletionPreviewConfig::default(),
            8,
            true,
        );
        assert_eq!(
            completion_line(input.completion().unwrap()),
            "\x1b[4mlook\x1b[24m  loot"
        );
    }

    #[test]
    fn reverse_search_leader_marks_failure() {
        assert_eq!(
            reverse_search_leader("look", false),
            "(reverse-i-search) 'look': "
        );
        assert_eq!(
            reverse_search_leader("zzz", true),
            "(failed reverse-i-search) 'zzz': "
        );
    }

    #[test]
    fn blank_leader_is_skipped_after_blank_transcript() {
        assert!(blank_leader(true, false));
        assert!(!blank_leader(true, true));
        assert!(!blank_leader(false, false));
        assert!(is_blank_line(""));
        assert!(is_blank_line("\x1b[0m"));
        assert!(!is_blank_line("text"));
    }
}
