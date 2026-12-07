use crossterm::event::{KeyCode, KeyModifiers};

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
    Tab,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct KeyContext {
    pub secret: bool,
    pub help_open: bool,
}

pub(super) fn input_action(
    code: KeyCode,
    modifiers: KeyModifiers,
    context: KeyContext,
) -> Option<InputAction> {
    let control = modifiers.contains(KeyModifiers::CONTROL);
    let shift = modifiers.contains(KeyModifiers::SHIFT);
    let alt = modifiers.contains(KeyModifiers::ALT);

    if code == KeyCode::F(1) {
        return Some(InputAction::ToggleHelp);
    }
    if code == KeyCode::PageUp && context.help_open {
        return Some(InputAction::HelpPageUp);
    }
    if code == KeyCode::PageDown && context.help_open {
        return Some(InputAction::HelpPageDown);
    }

    let action = match code {
        KeyCode::Char('c' | 'C') if control => InputAction::Quit,
        KeyCode::Char('a' | 'A') if control => InputAction::MoveHome,
        KeyCode::Char('e' | 'E') if control => InputAction::MoveEnd,
        KeyCode::Char('w' | 'W') if control => InputAction::DeleteWordLeft,
        KeyCode::Char('u' | 'U') if control => InputAction::DeleteToStart,
        KeyCode::Char('k' | 'K') if control => InputAction::DeleteToEnd,
        KeyCode::Char('z' | 'Z') if control => InputAction::Undo,
        KeyCode::Char('y' | 'Y') if control => InputAction::Redo,
        KeyCode::Char('j' | 'J') if control => InputAction::InsertNewline,
        KeyCode::Char('b' | 'B') if alt => InputAction::MoveWordLeft,
        KeyCode::Char('f' | 'F') if alt => InputAction::MoveWordRight,
        KeyCode::Char('d' | 'D') if alt => InputAction::DeleteWordRight,
        KeyCode::Char('p' | 'P') if control && !context.secret => InputAction::HistoryPrevious,
        KeyCode::Char('n' | 'N') if control && !context.secret => InputAction::HistoryNext,
        KeyCode::Tab if context.secret => return None,
        KeyCode::Tab => InputAction::Tab,
        KeyCode::Char('\n') => InputAction::InsertNewline,
        KeyCode::Enter if shift || alt => InputAction::InsertNewline,
        KeyCode::Enter => InputAction::Submit,
        KeyCode::Char(ch) if !alt && !control => InputAction::InsertChar(ch),
        KeyCode::Backspace if control || alt => InputAction::DeleteWordLeft,
        KeyCode::Backspace => InputAction::Backspace,
        KeyCode::Delete if control || alt => InputAction::DeleteWordRight,
        KeyCode::Delete => InputAction::Delete,
        KeyCode::Left if (control || alt) && shift => InputAction::MoveWordLeftSelecting,
        KeyCode::Left if control || alt => InputAction::MoveWordLeft,
        KeyCode::Left if shift => InputAction::MoveLeftSelecting,
        KeyCode::Left => InputAction::MoveLeft,
        KeyCode::Right if (control || alt) && shift => InputAction::MoveWordRightSelecting,
        KeyCode::Right if control || alt => InputAction::MoveWordRight,
        KeyCode::Right if shift => InputAction::MoveRightSelecting,
        KeyCode::Right => InputAction::MoveRight,
        KeyCode::Home if shift => InputAction::MoveHomeSelecting,
        KeyCode::Home => InputAction::MoveHome,
        KeyCode::End if shift => InputAction::MoveEndSelecting,
        KeyCode::End => InputAction::MoveEnd,
        KeyCode::Up if context.secret => return None,
        KeyCode::Up if shift => InputAction::MoveUpSelecting,
        KeyCode::Up => InputAction::MoveUp,
        KeyCode::Down if context.secret => return None,
        KeyCode::Down if shift => InputAction::MoveDownSelecting,
        KeyCode::Down => InputAction::MoveDown,
        KeyCode::Esc => InputAction::Escape,
        _ => return None,
    };
    Some(action)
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

    #[test]
    fn maps_readline_navigation_and_history() {
        assert_eq!(
            input_action(KeyCode::Char('a'), KeyModifiers::CONTROL, context()),
            Some(InputAction::MoveHome)
        );
        assert_eq!(
            input_action(KeyCode::Char('e'), KeyModifiers::CONTROL, context()),
            Some(InputAction::MoveEnd)
        );
        assert_eq!(
            input_action(KeyCode::Char('p'), KeyModifiers::CONTROL, context()),
            Some(InputAction::HistoryPrevious)
        );
        assert_eq!(
            input_action(KeyCode::Char('n'), KeyModifiers::CONTROL, context()),
            Some(InputAction::HistoryNext)
        );
        assert_eq!(
            input_action(KeyCode::Tab, KeyModifiers::NONE, context()),
            Some(InputAction::Tab)
        );
    }

    #[test]
    fn secret_input_disables_history_navigation() {
        let secret = KeyContext {
            secret: true,
            help_open: false,
        };
        assert_eq!(input_action(KeyCode::Up, KeyModifiers::NONE, secret), None);
        assert_eq!(
            input_action(KeyCode::Char('p'), KeyModifiers::CONTROL, secret),
            None
        );
        assert_eq!(input_action(KeyCode::Tab, KeyModifiers::NONE, secret), None);
    }

    #[test]
    fn help_pages_require_open_help() {
        assert_eq!(
            input_action(KeyCode::PageUp, KeyModifiers::NONE, context()),
            None
        );
        assert_eq!(
            input_action(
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
                input_action(KeyCode::Backspace, modifiers, context()),
                Some(InputAction::DeleteWordLeft)
            );
            assert_eq!(
                input_action(KeyCode::Delete, modifiers, context()),
                Some(InputAction::DeleteWordRight)
            );
        }
        assert_eq!(
            input_action(KeyCode::Char('b'), KeyModifiers::ALT, context()),
            Some(InputAction::MoveWordLeft)
        );
        assert_eq!(
            input_action(KeyCode::Char('f'), KeyModifiers::ALT, context()),
            Some(InputAction::MoveWordRight)
        );
        assert_eq!(
            input_action(KeyCode::Char('d'), KeyModifiers::ALT, context()),
            Some(InputAction::DeleteWordRight)
        );
        assert_eq!(
            input_action(KeyCode::Left, KeyModifiers::ALT, context()),
            Some(InputAction::MoveWordLeft)
        );
        assert_eq!(
            input_action(KeyCode::Right, KeyModifiers::ALT, context()),
            Some(InputAction::MoveWordRight)
        );
    }

    #[test]
    fn maps_submit_and_editing() {
        assert_eq!(
            input_action(KeyCode::Enter, KeyModifiers::NONE, context()),
            Some(InputAction::Submit)
        );
        assert_eq!(
            input_action(KeyCode::Enter, KeyModifiers::SHIFT, context()),
            Some(InputAction::InsertNewline)
        );
        assert_eq!(
            input_action(KeyCode::Char('x'), KeyModifiers::NONE, context()),
            Some(InputAction::InsertChar('x'))
        );
    }
}
