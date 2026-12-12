//! Runtime shell-variable subscription and snapshot.

use std::collections::BTreeMap;

use halbarad_engine::MudEngine;

use crate::config::ShellBindings;

pub(crate) struct ShellVars {
    names: Vec<String>,
    values: BTreeMap<String, String>,
}

impl ShellVars {
    pub(crate) fn new(bindings: &ShellBindings) -> Self {
        Self {
            names: bindings.variable_names(),
            values: BTreeMap::new(),
        }
    }

    pub(crate) fn set_bindings(&mut self, bindings: &ShellBindings) {
        self.names = bindings.variable_names();
        self.values.clear();
    }

    pub(crate) fn values(&self) -> &BTreeMap<String, String> {
        &self.values
    }

    pub(crate) fn poll<E: MudEngine>(&mut self, engine: &E) -> bool {
        if self.names.is_empty() {
            return false;
        }
        let values = engine
            .shell_vars(&self.names)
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
                    while let Some(next) = chars.next() {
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
