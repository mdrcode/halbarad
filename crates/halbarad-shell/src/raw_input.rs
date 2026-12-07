use crossterm::event::{KeyCode, KeyModifiers};

/// Encode one terminal key for character-at-a-time protocols.
pub fn character_input(code: KeyCode, modifiers: KeyModifiers) -> Option<Vec<u8>> {
    let control = modifiers.contains(KeyModifiers::CONTROL);
    match code {
        KeyCode::Char(ch) if control => {
            let lower = ch.to_ascii_lowercase();
            lower
                .is_ascii_lowercase()
                .then(|| vec![(lower as u8) & 0x1f])
        }
        KeyCode::Char(ch) => {
            let mut bytes = Vec::new();
            if modifiers.contains(KeyModifiers::ALT) {
                bytes.push(0x1b);
            }
            let mut buffer = [0u8; 4];
            bytes.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
            Some(bytes)
        }
        KeyCode::Enter => Some(b"\r\n".to_vec()),
        KeyCode::Tab => Some(vec![b'\t']),
        KeyCode::Backspace => Some(vec![0x7f]),
        KeyCode::Esc => Some(vec![0x1b]),
        KeyCode::Left => Some(b"\x1b[D".to_vec()),
        KeyCode::Right => Some(b"\x1b[C".to_vec()),
        KeyCode::Up => Some(b"\x1b[A".to_vec()),
        KeyCode::Down => Some(b"\x1b[B".to_vec()),
        KeyCode::Home => Some(b"\x1b[H".to_vec()),
        KeyCode::End => Some(b"\x1b[F".to_vec()),
        KeyCode::Delete => Some(b"\x1b[3~".to_vec()),
        KeyCode::Insert => Some(b"\x1b[2~".to_vec()),
        KeyCode::PageUp => Some(b"\x1b[5~".to_vec()),
        KeyCode::PageDown => Some(b"\x1b[6~".to_vec()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_character_mode_input() {
        assert_eq!(
            character_input(KeyCode::Char('a'), KeyModifiers::NONE),
            Some(b"a".to_vec())
        );
        assert_eq!(
            character_input(KeyCode::Char('c'), KeyModifiers::CONTROL),
            Some(vec![3])
        );
        assert_eq!(
            character_input(KeyCode::Enter, KeyModifiers::NONE),
            Some(b"\r\n".to_vec())
        );
        assert_eq!(
            character_input(KeyCode::Backspace, KeyModifiers::NONE),
            Some(vec![0x7f])
        );
        assert_eq!(
            character_input(KeyCode::Up, KeyModifiers::NONE),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            character_input(KeyCode::Char('x'), KeyModifiers::ALT),
            Some(b"\x1bx".to_vec())
        );
        assert_eq!(character_input(KeyCode::F(2), KeyModifiers::NONE), None);
    }
}
