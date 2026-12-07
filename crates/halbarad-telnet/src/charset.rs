//! RFC 2066 TELNET CHARSET subnegotiation helpers.

use crate::encoding::CharacterEncoding;

pub const REQUEST: u8 = 1;
pub const ACCEPTED: u8 = 2;
pub const REJECTED: u8 = 3;
pub const TTABLE_IS: u8 = 4;
pub const TTABLE_REJECTED: u8 = 5;
pub const TTABLE_ACK: u8 = 6;
pub const TTABLE_NAK: u8 = 7;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CharsetMessage {
    Request(Vec<String>),
    Accepted(String),
    Rejected,
}

/// Parse a CHARSET subnegotiation payload. TTABLE messages are ignored.
pub fn parse(payload: &[u8]) -> Option<CharsetMessage> {
    let (command, rest) = payload.split_first()?;
    match *command {
        REQUEST => {
            let separator = *rest.first()?;
            let names = rest[1..]
                .split(|byte| *byte == separator)
                .filter(|name| !name.is_empty())
                .map(|name| String::from_utf8_lossy(name).into_owned())
                .collect();
            Some(CharsetMessage::Request(names))
        }
        ACCEPTED => Some(CharsetMessage::Accepted(
            String::from_utf8_lossy(rest).into_owned(),
        )),
        REJECTED => Some(CharsetMessage::Rejected),
        _ => None,
    }
}

/// Encode a client-initiated CHARSET REQUEST.
pub fn request(encodings: &[CharacterEncoding]) -> Vec<u8> {
    let mut payload = vec![REQUEST, b' '];
    for (index, encoding) in encodings.iter().enumerate() {
        if index > 0 {
            payload.push(b' ');
        }
        payload.extend_from_slice(encoding.as_str().as_bytes());
    }
    payload
}

pub fn accepted(name: &str) -> Vec<u8> {
    let mut payload = vec![ACCEPTED];
    payload.extend_from_slice(name.as_bytes());
    payload
}

pub fn rejected() -> Vec<u8> {
    vec![REJECTED]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mume_charset_request() {
        assert_eq!(
            parse(b"\x01;UTF-8;ISO_8859-1:1987;ISO-8859-1;US-ASCII"),
            Some(CharsetMessage::Request(vec![
                "UTF-8".to_owned(),
                "ISO_8859-1:1987".to_owned(),
                "ISO-8859-1".to_owned(),
                "US-ASCII".to_owned(),
            ]))
        );
    }

    #[test]
    fn parses_charset_acceptance() {
        assert_eq!(
            parse(b"\x02UTF-8"),
            Some(CharsetMessage::Accepted("UTF-8".to_owned()))
        );
        assert_eq!(parse(b"\x03"), Some(CharsetMessage::Rejected));
    }

    #[test]
    fn encodes_request_and_acceptance() {
        assert_eq!(
            request(&[
                CharacterEncoding::Utf8,
                CharacterEncoding::Latin1,
                CharacterEncoding::Ascii
            ]),
            b"\x01 UTF-8 ISO-8859-1 US-ASCII"
        );
        assert_eq!(accepted("UTF-8"), b"\x02UTF-8");
    }
}
