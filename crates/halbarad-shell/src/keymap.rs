use halbarad_tui::{KeyCode, KeyModifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InputAction {
    Quit,
    Submit,
    ToggleHelp,
    HelpPageUp,
    HelpPageDown,
    MoveHome,
    MoveHomeSelecting,
    MoveEnd,
    MoveEndSelecting,
    MoveLeft,
    MoveLeftSelecting,
    MoveRight,
    MoveRightSelecting,
    MoveWordLeft,
    MoveWordLeftSelecting,
    MoveWordRight,
    MoveWordRightSelecting,
    MoveUp,
    MoveUpSelecting,
    MoveDown,
    MoveDownSelecting,
    HistoryPrevious,
    HistoryNext,
    HistorySearch,
    Tab,
    TabPrevious,
    DeleteWordLeft,
    DeleteWordRight,
    DeleteToStart,
    DeleteToEnd,
    Undo,
    Redo,
    InsertNewline,
    InsertChar(char),
    Backspace,
    Delete,
    Escape,
}

impl InputAction {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "quit" => Self::Quit,
            "submit" => Self::Submit,
            "toggle_help" => Self::ToggleHelp,
            "help_page_up" => Self::HelpPageUp,
            "help_page_down" => Self::HelpPageDown,
            "move_home" => Self::MoveHome,
            "move_home_selecting" => Self::MoveHomeSelecting,
            "move_end" => Self::MoveEnd,
            "move_end_selecting" => Self::MoveEndSelecting,
            "move_left" => Self::MoveLeft,
            "move_left_selecting" => Self::MoveLeftSelecting,
            "move_right" => Self::MoveRight,
            "move_right_selecting" => Self::MoveRightSelecting,
            "move_word_left" => Self::MoveWordLeft,
            "move_word_left_selecting" => Self::MoveWordLeftSelecting,
            "move_word_right" => Self::MoveWordRight,
            "move_word_right_selecting" => Self::MoveWordRightSelecting,
            "move_up" => Self::MoveUp,
            "move_up_selecting" => Self::MoveUpSelecting,
            "move_down" => Self::MoveDown,
            "move_down_selecting" => Self::MoveDownSelecting,
            "history_previous" => Self::HistoryPrevious,
            "history_next" => Self::HistoryNext,
            "history_search" => Self::HistorySearch,
            "tab" => Self::Tab,
            "tab_previous" => Self::TabPrevious,
            "delete_word_left" => Self::DeleteWordLeft,
            "delete_word_right" => Self::DeleteWordRight,
            "delete_to_start" => Self::DeleteToStart,
            "delete_to_end" => Self::DeleteToEnd,
            "undo" => Self::Undo,
            "redo" => Self::Redo,
            "insert_newline" => Self::InsertNewline,
            "backspace" => Self::Backspace,
            "delete" => Self::Delete,
            "escape" => Self::Escape,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct KeyContext {
    pub secret: bool,
    pub help_open: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContextFilter {
    Any,
    NotSecret,
    HelpOpen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeyBinding {
    code: KeyCode,
    modifiers: KeyModifiers,
    action: InputAction,
    context: ContextFilter,
}

impl KeyBinding {
    const fn new(
        code: KeyCode,
        modifiers: KeyModifiers,
        action: InputAction,
        context: ContextFilter,
    ) -> Self {
        Self {
            code,
            modifiers,
            action,
            context,
        }
    }

    fn matches(&self, code: KeyCode, modifiers: KeyModifiers, context: KeyContext) -> bool {
        if self.context == ContextFilter::NotSecret && context.secret {
            return false;
        }
        if self.context == ContextFilter::HelpOpen && !context.help_open {
            return false;
        }
        if !code_matches(self.code, code) {
            return false;
        }
        modifier_matches(self.code, self.modifiers, modifiers)
    }
}

fn code_matches(expected: KeyCode, actual: KeyCode) -> bool {
    match (expected, actual) {
        (KeyCode::Char(expected), KeyCode::Char(actual)) => {
            expected == actual || expected.eq_ignore_ascii_case(&actual)
        }
        _ => expected == actual,
    }
}

fn modifier_matches(expected_code: KeyCode, expected: KeyModifiers, actual: KeyModifiers) -> bool {
    let relevant = KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT;
    let expected = expected & relevant;
    let actual = actual & relevant;
    if matches!(expected_code, KeyCode::Char(_))
        && expected.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        // Ctrl/Alt character bindings ignore Shift so `Ctrl-C` and
        // `Ctrl-Shift-C` reach the same action.
        actual & (KeyModifiers::CONTROL | KeyModifiers::ALT)
            == expected & (KeyModifiers::CONTROL | KeyModifiers::ALT)
    } else if expected.is_empty() {
        actual.is_empty()
    } else {
        actual.contains(expected)
    }
}

/// Configurable key bindings. Defaults are compiled in and config entries
/// override them by appearing first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keymap {
    bindings: Vec<KeyBinding>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self {
            bindings: default_bindings(),
        }
    }
}

impl Keymap {
    /// Apply `[shell.keys]` entries over the default bindings.
    #[cfg(test)]
    pub(crate) fn from_value(value: &toml::Value) -> Result<Self, String> {
        let mut keymap = Self::default();
        if let Some(shell_value) = value.get("shell") {
            let shell = shell_value
                .as_table()
                .ok_or_else(|| "shell must be a table".to_owned())?;
            keymap.apply_shell_table(shell)?;
        }
        Ok(keymap)
    }

    /// Apply `[shell.keys]` entries over the current bindings.
    pub(crate) fn apply_shell_table(&mut self, shell: &toml::Table) -> Result<(), String> {
        let Some(keys_value) = shell.get("keys") else {
            return Ok(());
        };
        let keys = keys_value
            .as_table()
            .ok_or_else(|| "shell.keys must be a table".to_owned())?;

        let mut custom = Vec::new();
        for (spec, action) in keys {
            let action = action
                .as_str()
                .ok_or_else(|| format!("shell.keys.{spec} must be a string"))?;
            let action = InputAction::parse(action)
                .ok_or_else(|| format!("unknown key action: {action}"))?;
            let (code, modifiers) =
                parse_key(spec).ok_or_else(|| format!("unknown key binding: {spec}"))?;
            custom.push(KeyBinding::new(code, modifiers, action, ContextFilter::Any));
        }
        custom.extend(std::mem::take(&mut self.bindings));
        self.bindings = custom;
        Ok(())
    }

    pub(super) fn input_action(
        &self,
        code: KeyCode,
        modifiers: KeyModifiers,
        context: KeyContext,
    ) -> Option<InputAction> {
        if let Some(action) = self
            .bindings
            .iter()
            .find(|binding| binding.matches(code, modifiers, context))
            .map(|binding| binding.action)
        {
            return Some(action);
        }
        if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && let KeyCode::Char(ch) = code
        {
            return Some(InputAction::InsertChar(ch));
        }
        None
    }
}

fn default_bindings() -> Vec<KeyBinding> {
    use ContextFilter::{Any, HelpOpen, NotSecret};
    use InputAction::*;

    let alt = KeyModifiers::ALT;
    let control = KeyModifiers::CONTROL;
    let none = KeyModifiers::NONE;
    let shift = KeyModifiers::SHIFT;

    vec![
        KeyBinding::new(KeyCode::F(1), none, ToggleHelp, Any),
        KeyBinding::new(KeyCode::PageUp, none, HelpPageUp, HelpOpen),
        KeyBinding::new(KeyCode::PageDown, none, HelpPageDown, HelpOpen),
        KeyBinding::new(KeyCode::Char('c'), control, Quit, Any),
        KeyBinding::new(KeyCode::Char('a'), control, MoveHome, Any),
        KeyBinding::new(KeyCode::Char('e'), control, MoveEnd, Any),
        KeyBinding::new(KeyCode::Char('w'), control, DeleteWordLeft, Any),
        KeyBinding::new(KeyCode::Char('u'), control, DeleteToStart, Any),
        KeyBinding::new(KeyCode::Char('k'), control, DeleteToEnd, Any),
        KeyBinding::new(KeyCode::Char('z'), control, Undo, Any),
        KeyBinding::new(KeyCode::Char('y'), control, Redo, Any),
        KeyBinding::new(KeyCode::Char('j'), control, InsertNewline, Any),
        KeyBinding::new(KeyCode::Char('b'), alt, MoveWordLeft, Any),
        KeyBinding::new(KeyCode::Char('f'), alt, MoveWordRight, Any),
        KeyBinding::new(KeyCode::Char('d'), alt, DeleteWordRight, Any),
        KeyBinding::new(KeyCode::Char('p'), control, HistoryPrevious, NotSecret),
        KeyBinding::new(KeyCode::Char('n'), control, HistoryNext, NotSecret),
        KeyBinding::new(KeyCode::Char('r'), control, HistorySearch, NotSecret),
        KeyBinding::new(KeyCode::Tab, none, Tab, NotSecret),
        KeyBinding::new(KeyCode::BackTab, shift, TabPrevious, NotSecret),
        KeyBinding::new(KeyCode::Char('\n'), none, InsertNewline, Any),
        KeyBinding::new(KeyCode::Enter, shift, InsertNewline, Any),
        KeyBinding::new(KeyCode::Enter, alt, InsertNewline, Any),
        KeyBinding::new(KeyCode::Enter, none, Submit, Any),
        KeyBinding::new(KeyCode::Backspace, control, DeleteWordLeft, Any),
        KeyBinding::new(KeyCode::Backspace, alt, DeleteWordLeft, Any),
        KeyBinding::new(KeyCode::Backspace, none, Backspace, Any),
        KeyBinding::new(KeyCode::Delete, control, DeleteWordRight, Any),
        KeyBinding::new(KeyCode::Delete, alt, DeleteWordRight, Any),
        KeyBinding::new(KeyCode::Delete, none, Delete, Any),
        KeyBinding::new(KeyCode::Left, control | shift, MoveWordLeftSelecting, Any),
        KeyBinding::new(KeyCode::Left, alt | shift, MoveWordLeftSelecting, Any),
        KeyBinding::new(KeyCode::Left, control, MoveWordLeft, Any),
        KeyBinding::new(KeyCode::Left, alt, MoveWordLeft, Any),
        KeyBinding::new(KeyCode::Left, shift, MoveLeftSelecting, Any),
        KeyBinding::new(KeyCode::Left, none, MoveLeft, Any),
        KeyBinding::new(KeyCode::Right, control | shift, MoveWordRightSelecting, Any),
        KeyBinding::new(KeyCode::Right, alt | shift, MoveWordRightSelecting, Any),
        KeyBinding::new(KeyCode::Right, control, MoveWordRight, Any),
        KeyBinding::new(KeyCode::Right, alt, MoveWordRight, Any),
        KeyBinding::new(KeyCode::Right, shift, MoveRightSelecting, Any),
        KeyBinding::new(KeyCode::Right, none, MoveRight, Any),
        KeyBinding::new(KeyCode::Home, shift, MoveHomeSelecting, Any),
        KeyBinding::new(KeyCode::Home, none, MoveHome, Any),
        KeyBinding::new(KeyCode::End, shift, MoveEndSelecting, Any),
        KeyBinding::new(KeyCode::End, none, MoveEnd, Any),
        KeyBinding::new(KeyCode::Up, shift, MoveUpSelecting, NotSecret),
        KeyBinding::new(KeyCode::Up, none, MoveUp, NotSecret),
        KeyBinding::new(KeyCode::Down, shift, MoveDownSelecting, NotSecret),
        KeyBinding::new(KeyCode::Down, none, MoveDown, NotSecret),
        KeyBinding::new(KeyCode::Esc, none, Escape, Any),
    ]
}

struct KeyHelpEntry {
    line: &'static str,
    // Checked by the unit test that keeps help rows aligned with defaults.
    #[allow(dead_code)]
    actions: &'static [InputAction],
}

const KEY_HELP: &[KeyHelpEntry] = &[
    KeyHelpEntry {
        line: "Enter           submit; blank line",
        actions: &[InputAction::Submit],
    },
    KeyHelpEntry {
        line: "Shift/Alt-Enter newline; Ctrl-J newline",
        actions: &[InputAction::InsertNewline],
    },
    KeyHelpEntry {
        line: "Esc             cancel search/completion/selection or clear input",
        actions: &[InputAction::Escape],
    },
    KeyHelpEntry {
        line: "Shift-arrows    extend selection",
        actions: &[
            InputAction::MoveLeftSelecting,
            InputAction::MoveRightSelecting,
            InputAction::MoveUpSelecting,
            InputAction::MoveDownSelecting,
            InputAction::MoveWordLeftSelecting,
            InputAction::MoveWordRightSelecting,
        ],
    },
    KeyHelpEntry {
        line: "Shift-Home/End  extend selection",
        actions: &[
            InputAction::MoveHomeSelecting,
            InputAction::MoveEndSelecting,
        ],
    },
    KeyHelpEntry {
        line: "Left/Right      move cursor",
        actions: &[InputAction::MoveLeft, InputAction::MoveRight],
    },
    KeyHelpEntry {
        line: "Ctrl/Alt-Left/Right  move by word",
        actions: &[InputAction::MoveWordLeft, InputAction::MoveWordRight],
    },
    KeyHelpEntry {
        line: "Alt-B/F          move by word",
        actions: &[InputAction::MoveWordLeft, InputAction::MoveWordRight],
    },
    KeyHelpEntry {
        line: "Home/End Ctrl-A/E line start/end",
        actions: &[InputAction::MoveHome, InputAction::MoveEnd],
    },
    KeyHelpEntry {
        line: "Backspace/Delete delete before/at cursor",
        actions: &[InputAction::Backspace, InputAction::Delete],
    },
    KeyHelpEntry {
        line: "Ctrl-W Ctrl-Backspace Alt-Backspace delete word left",
        actions: &[InputAction::DeleteWordLeft],
    },
    KeyHelpEntry {
        line: "Ctrl-U/K        delete to start/end",
        actions: &[InputAction::DeleteToStart, InputAction::DeleteToEnd],
    },
    KeyHelpEntry {
        line: "Alt-D Ctrl-Delete Alt-Delete delete word right",
        actions: &[InputAction::DeleteWordRight],
    },
    KeyHelpEntry {
        line: "Ctrl-Z/Y        undo/redo",
        actions: &[InputAction::Undo, InputAction::Redo],
    },
    KeyHelpEntry {
        line: "Up/Down Ctrl-P/N input history",
        actions: &[
            InputAction::MoveUp,
            InputAction::MoveDown,
            InputAction::HistoryPrevious,
            InputAction::HistoryNext,
        ],
    },
    KeyHelpEntry {
        line: "Ctrl-R          reverse search; repeat for older, Enter accepts, Esc cancels",
        actions: &[InputAction::HistorySearch],
    },
    KeyHelpEntry {
        line: "Tab             empty/history: history; else complete",
        actions: &[InputAction::Tab],
    },
    KeyHelpEntry {
        line: "Shift-Tab       cycle completions backward",
        actions: &[InputAction::TabPrevious],
    },
    KeyHelpEntry {
        line: "PageUp/PageDown scroll this pane",
        actions: &[InputAction::HelpPageUp, InputAction::HelpPageDown],
    },
    KeyHelpEntry {
        line: "F1              toggle help",
        actions: &[InputAction::ToggleHelp],
    },
    KeyHelpEntry {
        line: "Ctrl-C          quit",
        actions: &[InputAction::Quit],
    },
    KeyHelpEntry {
        line: "Paste           bracketed paste",
        actions: &[],
    },
    KeyHelpEntry {
        line: "Secret input: history and Tab completion are disabled",
        actions: &[],
    },
];

/// User-visible default keybinding help rows.
pub fn keybinding_help_lines() -> Vec<String> {
    KEY_HELP.iter().map(|entry| entry.line.to_owned()).collect()
}

fn parse_key(spec: &str) -> Option<(KeyCode, KeyModifiers)> {
    let spec = spec.trim().to_ascii_lowercase();
    let mut parts: Vec<&str> = spec.split('+').collect();
    if parts.len() == 1 {
        let mut tokens = Vec::new();
        let mut rest = spec.as_str();
        while let Some((head, tail)) = rest.split_once('-') {
            if matches!(head, "ctrl" | "control" | "alt" | "shift") {
                tokens.push(head);
                rest = tail;
            } else {
                break;
            }
        }
        tokens.push(rest);
        parts = tokens;
    }

    let key = parts.pop()?;
    let mut modifiers = KeyModifiers::NONE;
    for part in parts {
        modifiers |= match part {
            "ctrl" | "control" => KeyModifiers::CONTROL,
            "alt" => KeyModifiers::ALT,
            "shift" => KeyModifiers::SHIFT,
            _ => return None,
        };
    }
    let mut code = parse_key_code(key)?;
    if code == KeyCode::BackTab || (code == KeyCode::Tab && modifiers.contains(KeyModifiers::SHIFT))
    {
        code = KeyCode::BackTab;
        modifiers |= KeyModifiers::SHIFT;
    }
    Some((code, modifiers))
}

fn parse_key_code(key: &str) -> Option<KeyCode> {
    Some(match key {
        "enter" | "return" => KeyCode::Enter,
        "tab" => KeyCode::Tab,
        "backtab" => KeyCode::BackTab,
        "esc" | "escape" => KeyCode::Esc,
        "backspace" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" | "pgup" => KeyCode::PageUp,
        "pagedown" | "pgdn" => KeyCode::PageDown,
        "space" => KeyCode::Char(' '),
        _ => {
            if let Some(number) = key.strip_prefix('f').and_then(|n| n.parse().ok())
                && (1..=12).contains(&number)
            {
                KeyCode::F(number)
            } else {
                let mut chars = key.chars();
                let ch = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                KeyCode::Char(ch)
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> KeyContext {
        KeyContext {
            secret: false,
            help_open: false,
        }
    }

    fn action(code: KeyCode, modifiers: KeyModifiers) -> Option<InputAction> {
        Keymap::default().input_action(code, modifiers, context())
    }

    #[test]
    fn maps_readline_navigation_and_history() {
        assert_eq!(
            action(KeyCode::Char('a'), KeyModifiers::CONTROL),
            Some(InputAction::MoveHome)
        );
        assert_eq!(
            action(KeyCode::Char('e'), KeyModifiers::CONTROL),
            Some(InputAction::MoveEnd)
        );
        assert_eq!(
            action(KeyCode::Char('p'), KeyModifiers::CONTROL),
            Some(InputAction::HistoryPrevious)
        );
        assert_eq!(
            action(KeyCode::Char('n'), KeyModifiers::CONTROL),
            Some(InputAction::HistoryNext)
        );
        assert_eq!(
            action(KeyCode::Char('r'), KeyModifiers::CONTROL),
            Some(InputAction::HistorySearch)
        );
        assert_eq!(
            action(KeyCode::Tab, KeyModifiers::NONE),
            Some(InputAction::Tab)
        );
        assert_eq!(
            action(KeyCode::BackTab, KeyModifiers::SHIFT),
            Some(InputAction::TabPrevious)
        );
    }

    #[test]
    fn secret_input_disables_history_navigation() {
        let secret = KeyContext {
            secret: true,
            help_open: false,
        };
        assert_eq!(
            Keymap::default().input_action(KeyCode::Up, KeyModifiers::NONE, secret),
            None
        );
        assert_eq!(
            Keymap::default().input_action(KeyCode::Char('p'), KeyModifiers::CONTROL, secret),
            None
        );
        assert_eq!(
            Keymap::default().input_action(KeyCode::Char('r'), KeyModifiers::CONTROL, secret),
            None
        );
        assert_eq!(
            Keymap::default().input_action(KeyCode::Tab, KeyModifiers::NONE, secret),
            None
        );
        assert_eq!(
            Keymap::default().input_action(KeyCode::BackTab, KeyModifiers::SHIFT, secret),
            None
        );
    }

    #[test]
    fn help_pages_require_open_help() {
        assert_eq!(action(KeyCode::PageUp, KeyModifiers::NONE), None);
        assert_eq!(
            Keymap::default().input_action(
                KeyCode::PageUp,
                KeyModifiers::NONE,
                KeyContext {
                    secret: false,
                    help_open: true
                }
            ),
            Some(InputAction::HelpPageUp)
        );
    }

    #[test]
    fn maps_readline_word_editing_aliases() {
        for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
            assert_eq!(
                action(KeyCode::Backspace, modifiers),
                Some(InputAction::DeleteWordLeft)
            );
            assert_eq!(
                action(KeyCode::Delete, modifiers),
                Some(InputAction::DeleteWordRight)
            );
        }
        assert_eq!(
            action(KeyCode::Char('b'), KeyModifiers::ALT),
            Some(InputAction::MoveWordLeft)
        );
        assert_eq!(
            action(KeyCode::Char('f'), KeyModifiers::ALT),
            Some(InputAction::MoveWordRight)
        );
        assert_eq!(
            action(KeyCode::Char('d'), KeyModifiers::ALT),
            Some(InputAction::DeleteWordRight)
        );
        assert_eq!(
            action(KeyCode::Left, KeyModifiers::ALT),
            Some(InputAction::MoveWordLeft)
        );
        assert_eq!(
            action(KeyCode::Right, KeyModifiers::ALT),
            Some(InputAction::MoveWordRight)
        );
    }

    #[test]
    fn maps_submit_and_editing() {
        assert_eq!(
            action(KeyCode::Enter, KeyModifiers::NONE),
            Some(InputAction::Submit)
        );
        assert_eq!(
            action(KeyCode::Enter, KeyModifiers::SHIFT),
            Some(InputAction::InsertNewline)
        );
        assert_eq!(
            action(KeyCode::Char('x'), KeyModifiers::NONE),
            Some(InputAction::InsertChar('x'))
        );
    }

    #[test]
    fn config_bindings_override_defaults() {
        let value: toml::Value = toml::from_str(
            r#"
                [shell.keys]
                "ctrl-l" = "toggle_help"
                "alt-enter" = "submit"
                "shift-tab" = "history_previous"
            "#,
        )
        .unwrap();
        let keymap = Keymap::from_value(&value).unwrap();
        assert_eq!(
            keymap.input_action(KeyCode::Char('l'), KeyModifiers::CONTROL, context()),
            Some(InputAction::ToggleHelp)
        );
        assert_eq!(
            keymap.input_action(KeyCode::Enter, KeyModifiers::ALT, context()),
            Some(InputAction::Submit)
        );
        assert_eq!(
            keymap.input_action(KeyCode::BackTab, KeyModifiers::SHIFT, context()),
            Some(InputAction::HistoryPrevious)
        );
    }

    #[test]
    fn key_help_documents_every_default_action() {
        let documented: Vec<InputAction> = KEY_HELP
            .iter()
            .flat_map(|entry| entry.actions.iter().copied())
            .collect();
        for binding in default_bindings() {
            if matches!(binding.action, InputAction::InsertChar(_)) {
                continue;
            }
            assert!(
                documented.contains(&binding.action),
                "undocumented key action: {:?}",
                binding.action
            );
        }
    }
}
