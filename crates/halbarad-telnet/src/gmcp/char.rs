//! GMCP Char package messages.

use serde_json::Value;

pub const NAME: &str = "Char.Name";

/// Decode a GMCP `Char.Name` payload from its raw text and pre-parsed JSON.
///
/// `Some(Some(name))` identifies the active character, `Some(None)` means
/// the payload explicitly cleared the character, and `None` means malformed
/// JSON or a non-object payload.
pub fn decode(raw: &str, json: Option<&Value>) -> Option<Option<String>> {
    if raw.trim().is_empty() {
        return Some(None);
    }
    let value = json?;
    let Some(object) = value.as_object() else {
        tracing::warn!(package = NAME, "gmcp Char.Name payload is not an object");
        return None;
    };
    for key in ["name", "fullname"] {
        if let Some(name) = object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            return Some(Some(name.to_owned()));
        }
    }
    Some(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_payload(raw: &str) -> Option<Option<String>> {
        let json = if raw.trim().is_empty() {
            None
        } else {
            super::super::parse_json(NAME, raw)
        };
        decode(raw, json.as_ref())
    }

    #[test]
    fn identifies_character_from_char_name_json() {
        assert_eq!(
            decode_payload(r#"{"name":"Helfric"}"#),
            Some(Some("Helfric".to_owned()))
        );
        assert_eq!(
            decode_payload(r#"{"fullname":"Helfric the Man"}"#),
            Some(Some("Helfric the Man".to_owned()))
        );
    }

    #[test]
    fn decodes_cleared_character_and_rejects_malformed_json() {
        assert_eq!(decode_payload(r#"{"name":"  "}"#), Some(None));
        assert_eq!(decode_payload("{}"), Some(None));
        assert_eq!(decode_payload(""), Some(None));
        assert_eq!(decode_payload("{not json"), None);
        assert_eq!(decode_payload("[]"), None);
    }
}
