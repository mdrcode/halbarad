//! GMCP Char package messages.

pub const NAME: &str = "Char.Name";

/// Decode a GMCP `Char.Name` JSON payload.
///
/// `Some(Some(name))` identifies the active character, `Some(None)` means
/// the payload explicitly cleared the character, and `None` means malformed
/// JSON (which is logged) or a non-object payload.
pub fn decode(json: &str) -> Option<Option<String>> {
    if json.trim().is_empty() {
        return Some(None);
    }
    let value = super::parse_json(NAME, json)?;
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

    #[test]
    fn identifies_character_from_char_name_json() {
        assert_eq!(
            decode(r#"{"name":"Helfric"}"#),
            Some(Some("Helfric".to_owned()))
        );
        assert_eq!(
            decode(r#"{"fullname":"Helfric the Man"}"#),
            Some(Some("Helfric the Man".to_owned()))
        );
    }

    #[test]
    fn decodes_cleared_character_and_rejects_malformed_json() {
        assert_eq!(decode(r#"{"name":"  "}"#), Some(None));
        assert_eq!(decode("{}"), Some(None));
        assert_eq!(decode(""), Some(None));
        assert_eq!(decode("{not json"), None);
        assert_eq!(decode("[]"), None);
    }
}
