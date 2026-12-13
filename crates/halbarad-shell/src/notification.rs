//! Desktop-notification policy and OSC encoding.

use std::env;

use crate::config::{NotificationConfig, NotificationWhen};

const MAX_NOTIFICATION_BYTES: usize = 2048;
const DEFAULT_TITLE: &str = "Halbarad";

/// Focus is assumed until the terminal reports otherwise.
///
/// `Unknown` and `Focused` both suppress `background` notifications; only
/// `Backgrounded` delivers them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FocusState {
    /// No focus report has arrived yet; treated as focused.
    #[default]
    Unknown,
    Focused,
    Backgrounded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotificationProtocol {
    Osc9,
    Osc777,
    Osc99,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SkipReason {
    Disabled,
    Focused,
    UnknownFocus,
    Empty,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NotificationOutcome {
    Sequence(String),
    Skipped(SkipReason),
}

pub(crate) struct NotificationState {
    focus: FocusState,
    next_id: u64,
}

impl Default for NotificationState {
    fn default() -> Self {
        Self {
            focus: FocusState::Unknown,
            next_id: 1,
        }
    }
}

impl NotificationState {
    pub(crate) fn set_focus(&mut self, focused: bool) {
        self.focus = if focused {
            FocusState::Focused
        } else {
            FocusState::Backgrounded
        };
    }

    pub(crate) fn note_keypress(&mut self) {
        self.focus = FocusState::Focused;
    }

    pub(crate) fn prepare(
        &mut self,
        config: NotificationConfig,
        title: Option<&str>,
        body: &str,
    ) -> NotificationOutcome {
        match config.when {
            NotificationWhen::Never => return NotificationOutcome::Skipped(SkipReason::Disabled),
            NotificationWhen::Background => match self.focus {
                FocusState::Backgrounded => {}
                FocusState::Focused => {
                    return NotificationOutcome::Skipped(SkipReason::Focused);
                }
                FocusState::Unknown => {
                    return NotificationOutcome::Skipped(SkipReason::UnknownFocus);
                }
            },
            NotificationWhen::Always => {}
        }

        let title = title.map(sanitize).filter(|title| !title.is_empty());
        let body = sanitize(body);
        if title.is_none() && body.is_empty() {
            return NotificationOutcome::Skipped(SkipReason::Empty);
        }
        let title = title.as_deref().unwrap_or(DEFAULT_TITLE);

        let protocol = protocol_for(
            &env::var("TERM").unwrap_or_default(),
            &env::var("TERM_PROGRAM").unwrap_or_default(),
            env::var_os("KITTY_WINDOW_ID").is_some(),
        );
        let sequence = match protocol {
            NotificationProtocol::Osc9 => osc9(title, &body),
            NotificationProtocol::Osc777 => osc777(title, &body),
            NotificationProtocol::Osc99 => {
                let id = self.next_id;
                self.next_id = self.next_id.wrapping_add(1);
                osc99(id, title, &body)
            }
        };
        NotificationOutcome::Sequence(sequence)
    }
}

fn protocol_for(term: &str, term_program: &str, kitty_window: bool) -> NotificationProtocol {
    if kitty_window || term.contains("kitty") {
        NotificationProtocol::Osc99
    } else if term.contains("ghostty") || term_program == "ghostty" {
        NotificationProtocol::Osc777
    } else {
        NotificationProtocol::Osc9
    }
}

fn sanitize(text: &str) -> String {
    let mut output = String::new();
    for character in text.chars() {
        if character.is_control() {
            continue;
        }
        if output.len() + character.len_utf8() > MAX_NOTIFICATION_BYTES {
            break;
        }
        output.push(character);
    }
    output.trim().to_owned()
}

fn osc9(title: &str, body: &str) -> String {
    let message = if body.is_empty() { title } else { body };
    format!("\x1b]9;{message}\x1b\\")
}

fn osc777(title: &str, body: &str) -> String {
    format!("\x1b]777;notify;{title};{body}\x1b\\")
}

fn osc99(id: u64, title: &str, body: &str) -> String {
    format!("\x1b]99;i={id}:d=0:p=title;{title}\x1b\\\x1b]99;i={id}:p=body;{body}\x1b\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(focus: FocusState) -> NotificationState {
        NotificationState {
            focus,
            ..NotificationState::default()
        }
    }

    #[test]
    fn protocol_detection_prefers_kitty_then_ghostty() {
        assert_eq!(
            protocol_for("xterm-kitty", "", true),
            NotificationProtocol::Osc99
        );
        assert_eq!(
            protocol_for("xterm-256color", "ghostty", false),
            NotificationProtocol::Osc777
        );
        assert_eq!(
            protocol_for("xterm-256color", "iTerm.app", false),
            NotificationProtocol::Osc9
        );
    }

    #[test]
    fn sanitize_strips_controls_and_truncates() {
        assert_eq!(sanitize("a\x1b[31mb\x07\nc"), "a[31mbc");
        let long = "x".repeat(MAX_NOTIFICATION_BYTES + 10);
        assert_eq!(sanitize(&long).len(), MAX_NOTIFICATION_BYTES);
    }

    #[test]
    fn osc_sequences_are_well_formed() {
        assert_eq!(osc9("Title", "Body"), "\x1b]9;Body\x1b\\");
        assert_eq!(osc777("Title", "Body"), "\x1b]777;notify;Title;Body\x1b\\");
        assert_eq!(
            osc99(7, "Title", "Body"),
            "\x1b]99;i=7:d=0:p=title;Title\x1b\\\x1b]99;i=7:p=body;Body\x1b\\"
        );
    }

    #[test]
    fn background_policy_requires_lost_focus() {
        let config = NotificationConfig {
            when: NotificationWhen::Background,
        };
        assert_eq!(
            state(FocusState::Focused).prepare(config, None, "body"),
            NotificationOutcome::Skipped(SkipReason::Focused)
        );
        assert_eq!(
            state(FocusState::Unknown).prepare(config, None, "body"),
            NotificationOutcome::Skipped(SkipReason::UnknownFocus)
        );
        assert!(matches!(
            state(FocusState::Backgrounded).prepare(config, None, "body"),
            NotificationOutcome::Sequence(_)
        ));
    }

    #[test]
    fn never_and_always_override_focus() {
        let never = NotificationConfig {
            when: NotificationWhen::Never,
        };
        assert_eq!(
            state(FocusState::Backgrounded).prepare(never, None, "body"),
            NotificationOutcome::Skipped(SkipReason::Disabled)
        );

        let always = NotificationConfig {
            when: NotificationWhen::Always,
        };
        assert!(matches!(
            state(FocusState::Focused).prepare(always, None, "body"),
            NotificationOutcome::Sequence(_)
        ));
    }

    #[test]
    fn empty_notifications_are_skipped() {
        let config = NotificationConfig {
            when: NotificationWhen::Always,
        };
        assert_eq!(
            state(FocusState::Unknown).prepare(config, None, ""),
            NotificationOutcome::Skipped(SkipReason::Empty)
        );
    }
}
