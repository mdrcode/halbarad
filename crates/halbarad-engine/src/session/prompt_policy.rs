//! Readiness, echo, secret-input, and character-mode policy.

use crate::actions::{ShellAction, StatusEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EchoMode {
    pub enabled: bool,
    pub sga: bool,
}

#[derive(Debug, Default)]
pub(super) struct PromptPolicy {
    ready: bool,
    echo: Option<EchoMode>,
    secret: bool,
    secret_from_prompt: bool,
    character_mode: bool,
}

impl PromptPolicy {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn ready(&self) -> bool {
        self.ready
    }

    pub(super) fn echo(&self) -> Option<EchoMode> {
        self.echo
    }

    /// Record a normal server line. Returns true if this newly entered secret mode.
    pub(super) fn note_line(&mut self, text: &str) -> bool {
        self.ready = false;
        if is_secret_prompt(text) && !self.secret {
            self.secret = true;
            self.secret_from_prompt = true;
            true
        } else {
            false
        }
    }

    pub(super) fn prompt(&mut self, text: &str) -> Vec<ShellAction> {
        let mut actions = Vec::new();
        if is_secret_prompt(text) {
            if !self.secret {
                self.secret = true;
                self.secret_from_prompt = true;
                actions.push(ShellAction::Secret(true));
            }
            if self.character_mode {
                self.character_mode = false;
                actions.push(ShellAction::CharacterMode(false));
            }
        } else if self.secret {
            self.secret = false;
            self.secret_from_prompt = false;
            actions.push(ShellAction::Secret(false));
        }
        actions
    }

    pub(super) fn ready_event(&mut self) -> Vec<ShellAction> {
        self.ready = true;
        vec![ShellAction::Readiness(true)]
    }

    pub(super) fn echo_event(&mut self, enabled: bool, sga: bool) -> Vec<ShellAction> {
        self.echo = Some(EchoMode { enabled, sga });
        if enabled && !sga {
            self.secret = true;
            self.secret_from_prompt = false;
            self.character_mode = false;
            vec![
                ShellAction::Secret(true),
                ShellAction::CharacterMode(false),
                ShellAction::Status(StatusEvent::EchoMasked),
            ]
        } else if enabled {
            if self.secret && self.secret_from_prompt {
                self.character_mode = false;
                vec![
                    ShellAction::Secret(true),
                    ShellAction::CharacterMode(false),
                    ShellAction::Status(StatusEvent::EchoMasked),
                ]
            } else {
                self.secret = false;
                self.secret_from_prompt = false;
                self.character_mode = true;
                vec![
                    ShellAction::Secret(false),
                    ShellAction::CharacterMode(true),
                    ShellAction::Status(StatusEvent::EchoCharacter),
                ]
            }
        } else {
            self.secret = false;
            self.secret_from_prompt = false;
            self.character_mode = false;
            vec![
                ShellAction::Secret(false),
                ShellAction::CharacterMode(false),
                ShellAction::Status(StatusEvent::EchoClient),
            ]
        }
    }

    pub(super) fn secret_input(&mut self) -> Vec<ShellAction> {
        self.secret = false;
        self.secret_from_prompt = false;
        self.ready = false;
        vec![ShellAction::Readiness(false), ShellAction::SubmitSecret]
    }

    pub(super) fn password_input(&mut self) -> Vec<ShellAction> {
        let mut actions = vec![ShellAction::ClearPrompt];
        if !self.secret {
            self.secret = true;
            self.secret_from_prompt = true;
            actions.push(ShellAction::Secret(true));
        }
        actions.push(ShellAction::Status(StatusEvent::PasswordInput));
        actions
    }

    pub(super) fn submit(&mut self) -> Vec<ShellAction> {
        self.ready = false;
        vec![ShellAction::Readiness(false)]
    }
}

pub(super) fn is_secret_prompt(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let trimmed = lower.trim_end();
    let mentions_secret =
        lower.contains("password") || lower.contains("passphrase") || lower.contains("passwd");
    let prompt_shaped = trimmed.ends_with(':') || trimmed.ends_with('>');
    mentions_secret && prompt_shaped && trimmed.chars().count() <= 120
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_password_prompts_narrowly() {
        assert!(is_secret_prompt("Password:"));
        assert!(is_secret_prompt("Account password:"));
        assert!(is_secret_prompt("passwd> "));
        assert!(!is_secret_prompt("Password: Login accepted"));
        assert!(!is_secret_prompt("your password has expired"));
    }
}
