use std::borrow::Cow;
use std::fmt;

/// A text encoding negotiated with the peer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CharacterEncoding {
    /// UTF-8, the modern default.
    #[default]
    Utf8,
    /// ISO-8859-1 / Latin-1.
    Latin1,
    /// 7-bit US-ASCII.
    Ascii,
}

impl CharacterEncoding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Latin1 => "ISO-8859-1",
            Self::Ascii => "US-ASCII",
        }
    }

    /// Resolve common CHARSET names, including MUME's `ISO_8859-1:1987`.
    pub fn from_name(name: &str) -> Option<Self> {
        let normalized: String = name
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .map(|ch| ch.to_ascii_lowercase())
            .collect();
        if normalized == "utf8" {
            Some(Self::Utf8)
        } else if normalized.starts_with("iso88591") || normalized.starts_with("latin1") {
            Some(Self::Latin1)
        } else if normalized.starts_with("usascii") || normalized == "ascii" {
            Some(Self::Ascii)
        } else {
            None
        }
    }

    /// Decode application bytes into UTF-8 for the terminal renderer.
    pub fn decode<'a>(self, input: &'a [u8]) -> Cow<'a, [u8]> {
        match self {
            Self::Utf8 => Cow::Borrowed(input),
            Self::Latin1 => {
                let mut output = Vec::with_capacity(input.len());
                for &byte in input {
                    if byte < 0x80 {
                        output.push(byte);
                    } else {
                        let mut buffer = [0u8; 4];
                        output.extend_from_slice(
                            char::from(byte).encode_utf8(&mut buffer).as_bytes(),
                        );
                    }
                }
                Cow::Owned(output)
            }
            Self::Ascii => Cow::Owned(
                input
                    .iter()
                    .map(|&byte| if byte < 0x80 { byte } else { b'?' })
                    .collect(),
            ),
        }
    }

    /// Encode text submitted to the peer.
    pub fn encode(self, text: &str) -> Vec<u8> {
        match self {
            Self::Utf8 => text.as_bytes().to_vec(),
            Self::Latin1 => text
                .chars()
                .map(|ch| if (ch as u32) <= 0xff { ch as u8 } else { b'?' })
                .collect(),
            Self::Ascii => text
                .chars()
                .map(|ch| if ch.is_ascii() { ch as u8 } else { b'?' })
                .collect(),
        }
    }

    /// Encode raw character-at-a-time input.
    pub fn encode_bytes(self, bytes: &[u8]) -> Vec<u8> {
        match self {
            Self::Utf8 => bytes.to_vec(),
            Self::Latin1 | Self::Ascii => self.encode(&String::from_utf8_lossy(bytes)),
        }
    }
}

impl fmt::Display for CharacterEncoding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_charset_names() {
        assert_eq!(
            CharacterEncoding::from_name("UTF-8"),
            Some(CharacterEncoding::Utf8)
        );
        assert_eq!(
            CharacterEncoding::from_name("ISO_8859-1:1987"),
            Some(CharacterEncoding::Latin1)
        );
        assert_eq!(
            CharacterEncoding::from_name("latin1"),
            Some(CharacterEncoding::Latin1)
        );
        assert_eq!(
            CharacterEncoding::from_name("US-ASCII"),
            Some(CharacterEncoding::Ascii)
        );
        assert_eq!(CharacterEncoding::from_name("KOI8-R"), None);
    }

    #[test]
    fn decodes_latin1_accented_bytes() {
        assert_eq!(
            CharacterEncoding::Latin1.decode(b"Caf\xe9").as_ref(),
            "Café".as_bytes()
        );
    }

    #[test]
    fn encodes_latin1_and_ascii() {
        assert_eq!(CharacterEncoding::Latin1.encode("Café"), b"Caf\xe9");
        assert_eq!(CharacterEncoding::Ascii.encode("Café"), b"Caf?");
    }
}
