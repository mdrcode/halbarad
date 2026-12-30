//! Runtime shell-variable subscription and snapshot.

use std::collections::BTreeMap;

use halbarad_config::RuntimeConfig;

use crate::config::variable_names;

pub(crate) struct ShellVars {
    names: Vec<String>,
    values: BTreeMap<String, String>,
}

impl ShellVars {
    pub(crate) fn new(config: &RuntimeConfig) -> Self {
        Self {
            names: variable_names(config),
            values: BTreeMap::new(),
        }
    }

    pub(crate) fn names(&self) -> &[String] {
        &self.names
    }

    pub(crate) fn set_names(&mut self, names: Vec<String>) {
        self.names = names;
        self.values
            .retain(|name, _| self.names.iter().any(|existing| existing == name));
    }

    pub(crate) fn values(&self) -> &BTreeMap<String, String> {
        &self.values
    }

    pub(crate) fn update(&mut self, values: BTreeMap<String, String>) -> bool {
        if self.names.is_empty() {
            return false;
        }
        let values = values
            .into_iter()
            .map(|(name, value)| (name, sanitize_shell_value(&value)))
            .collect();
        if values == self.values {
            return false;
        }
        self.values = values;
        true
    }
}

/// Strip terminal control sequences from a variable value.
pub(crate) fn sanitize_shell_value(value: &str) -> String {
    let mut sanitized = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '\x1b' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\x07' {
                            break;
                        }
                        if next == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if !character.is_control() {
            sanitized.push(character);
        }
    }
    sanitized
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_control_sequences_in_values() {
        assert_eq!(sanitize_shell_value("a\nb\tc"), "abc");
        assert_eq!(sanitize_shell_value("\x1b[31mred\x1b[0m"), "red");
        assert_eq!(sanitize_shell_value("\x1b]0;title\x07ok"), "ok");
    }
}
