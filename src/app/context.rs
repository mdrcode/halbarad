use halbarad_connection::telnet::gmcp;

/// Extract a character name from a GMCP `Char.Name` payload.
pub(super) fn character_name_from_gmcp(payload: &[u8]) -> Option<String> {
    let message = gmcp::parse(payload)?;
    if !message.package.eq_ignore_ascii_case("Char.Name") {
        return None;
    }
    character_from_json(message.json)
}

fn character_from_json(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    for key in ["name", "fullname"] {
        if let Some(name) = value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            return Some(name.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_character_from_char_name_gmcp() {
        assert_eq!(
            character_name_from_gmcp(br#"Char.Name {"name":"Helfric"}"#),
            Some("Helfric".to_owned())
        );
        assert_eq!(
            character_name_from_gmcp(br#"Char.Name {"fullname":"Helfric the Man"}"#),
            Some("Helfric the Man".to_owned())
        );
    }

    #[test]
    fn ignores_unrelated_or_malformed_gmcp() {
        assert_eq!(
            character_name_from_gmcp(br#"Char.Vitals {"name":"Wrong"}"#),
            None
        );
        assert_eq!(character_name_from_gmcp(b"Char.Name {not json"), None);
        assert_eq!(
            character_name_from_gmcp(br#"Char.Name {"name":"  "}"#),
            None
        );
    }
}
