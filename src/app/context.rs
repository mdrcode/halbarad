use halbarad_connection::telnet::gmcp;
use halbarad_user_state::UserContext;

/// Tracks the active endpoint and character for user-state persistence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ContextTracker {
    current: UserContext,
}

impl ContextTracker {
    pub(super) fn new(endpoint: &str) -> Self {
        Self {
            current: UserContext::endpoint_only(endpoint),
        }
    }

    pub(super) fn current(&self) -> &UserContext {
        &self.current
    }

    /// Update the tracked character; returns whether the active context changed.
    pub(super) fn observe_character(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let next = self.current.clone().with_character(name);
        if next == self.current {
            return false;
        }
        self.current = next;
        true
    }

    /// Switch to a new endpoint, clearing any previous character identity.
    pub(super) fn set_endpoint(&mut self, endpoint: &str) {
        self.current = UserContext::endpoint_only(endpoint);
    }

    /// Keep the current endpoint but forget the character identity.
    pub(super) fn clear_character(&mut self) {
        let endpoint = self.current.endpoint().to_owned();
        self.current = UserContext::endpoint_only(endpoint);
    }
}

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

    #[test]
    fn updates_character_identity() {
        let mut tracker = ContextTracker::new(" telnet://mume.org:4242 ");
        assert_eq!(
            tracker.current,
            UserContext::endpoint_only(" telnet://mume.org:4242 ")
        );

        assert!(tracker.observe_character(" Helfric "));
        assert_eq!(
            tracker.current,
            UserContext::endpoint_only(" telnet://mume.org:4242 ").with_character("Helfric")
        );
        assert!(!tracker.observe_character("Helfric"));

        assert!(!tracker.observe_character("   "));
        assert_eq!(tracker.current.character(), Some("Helfric"));
        assert_eq!(
            tracker.current(),
            &UserContext::endpoint_only(" telnet://mume.org:4242 ").with_character("Helfric")
        );
    }

    #[test]
    fn endpoint_changes_and_disconnects_clear_character() {
        let mut tracker = ContextTracker::new("mume.org:4242");
        tracker.observe_character("Helfric");

        tracker.set_endpoint("other.example:4000");
        assert_eq!(
            tracker.current,
            UserContext::endpoint_only("other.example:4000")
        );

        assert!(tracker.observe_character("Grom"));
        tracker.clear_character();
        assert_eq!(
            tracker.current,
            UserContext::endpoint_only("other.example:4000")
        );
    }
}
