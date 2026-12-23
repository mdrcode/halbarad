//! Readiness, echo, secret-input, and character-mode policy.

use halbarad_connection::StatusEvent;

use crate::actions::EngineAction;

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

    pub(super) fn prompt(&mut self, text: &str) -> Vec<EngineAction> {
        let mut actions = Vec::new();
        if is_secret_prompt(text) {
            if !self.secret {
                self.secret = true;
                self.secret_from_prompt = true;
                actions.push(EngineAction::Secret(true));
            }
            if self.character_mode {
                self.character_mode = false;
                actions.push(EngineAction::CharacterMode(false));
            }
        } else if self.secret {
            self.secret = false;
            self.secret_from_prompt = false;
            actions.push(EngineAction::Secret(false));
        }
        actions
    }

    pub(super) fn ready_event(&mut self) -> Vec<EngineAction> {
        self.ready = true;
        vec![EngineAction::Readiness(true)]
    }

    pub(super) fn echo_event(&mut self, enabled: bool, sga: bool) -> Vec<EngineAction> {
        self.echo = Some(EchoMode { enabled, sga });
        if enabled && !sga {
            tracing::debug!(enabled = enabled, sga = sga, "echo mode masked");
            self.secret = true;
            self.secret_from_prompt = false;
            self.character_mode = false;
            vec![
                EngineAction::Secret(true),
                EngineAction::CharacterMode(false),
                EngineAction::Status(StatusEvent::EchoMasked),
            ]
        } else if enabled {
            if self.secret && self.secret_from_prompt {
                tracing::debug!(enabled = enabled, sga = sga, "echo mode masked");
                self.character_mode = false;
                vec![
                    EngineAction::Secret(true),
                    EngineAction::CharacterMode(false),
                    EngineAction::Status(StatusEvent::EchoMasked),
                ]
            } else {
                tracing::debug!(enabled = enabled, sga = sga, "echo mode character");
                self.secret = false;
                self.secret_from_prompt = false;
                self.character_mode = true;
                vec![
                    EngineAction::Secret(false),
                    EngineAction::CharacterMode(true),
                    EngineAction::Status(StatusEvent::EchoCharacter),
                ]
            }
        } else {
            tracing::debug!(enabled = enabled, sga = sga, "echo mode client");
            self.secret = false;
            self.secret_from_prompt = false;
            self.character_mode = false;
            vec![
                EngineAction::Secret(false),
                EngineAction::CharacterMode(false),
                EngineAction::Status(StatusEvent::EchoClient),
            ]
        }
    }

    pub(super) fn secret_input(&mut self) -> Vec<EngineAction> {
        self.secret = false;
        self.secret_from_prompt = false;
        self.ready = false;
        vec![EngineAction::Readiness(false), EngineAction::SubmitSecret]
    }

    pub(super) fn password_input(&mut self) -> Vec<EngineAction> {
        tracing::debug!("password input requested");
        let mut actions = vec![EngineAction::ClearPrompt];
        if !self.secret {
            self.secret = true;
            self.secret_from_prompt = true;
            actions.push(EngineAction::Secret(true));
        }
        actions.push(EngineAction::Status(StatusEvent::PasswordInput));
        actions
    }

    pub(super) fn submit(&mut self) -> Vec<EngineAction> {
        self.ready = false;
        vec![EngineAction::Readiness(false)]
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
