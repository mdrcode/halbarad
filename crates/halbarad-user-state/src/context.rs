use crate::UserContext;

/// Tracks the active endpoint and character for user-state persistence.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextTracker {
    current: UserContext,
}

impl ContextTracker {
    pub fn new(endpoint: &str) -> Self {
        Self {
            current: UserContext::endpoint_only(endpoint),
        }
    }

    pub fn disconnected() -> Self {
        Self::default()
    }

    pub fn current(&self) -> &UserContext {
        &self.current
    }

    /// Update the tracked character; returns whether the active context changed.
    pub fn observe_character(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let UserContext::Endpoint { character, .. } = &mut self.current else {
            return false;
        };
        if character.as_deref() == Some(name) {
            return false;
        }
        *character = Some(name.to_owned());
        true
    }

    /// Reset the tracked connection scope. `Some(endpoint)` starts a fresh
    /// endpoint-only context, clearing any previous character; `None` clears
    /// both endpoint and character for a disconnected shell.
    pub fn reset(&mut self, endpoint: Option<&str>) -> bool {
        let next = match endpoint {
            Some(endpoint) => UserContext::endpoint_only(endpoint),
            None => UserContext::Disconnected,
        };
        let changed = self.current != next;
        self.current = next;
        changed
    }

    /// Keep the current endpoint but forget the character identity.
    /// Returns whether the active context changed.
    pub fn clear_character(&mut self) -> bool {
        let UserContext::Endpoint { character, .. } = &mut self.current else {
            return false;
        };
        character.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_character_identity() {
        let mut tracker = ContextTracker::new(" telnet://mume.org:4242 ");
        assert_eq!(
            tracker.current(),
            &UserContext::endpoint_only(" telnet://mume.org:4242 ")
        );

        assert!(tracker.observe_character(" Helfric "));
        assert_eq!(
            tracker.current(),
            &UserContext::endpoint_only(" telnet://mume.org:4242 ").with_character("Helfric")
        );
        assert!(!tracker.observe_character("Helfric"));

        assert!(!tracker.observe_character("   "));
        assert_eq!(tracker.current().character(), Some("Helfric"));
    }

    #[test]
    fn reset_clears_character_for_endpoint_changes_and_disconnects() {
        let mut tracker = ContextTracker::new("mume.org:4242");
        tracker.observe_character("Helfric");

        assert!(tracker.reset(Some("mume.org:4242")));
        assert_eq!(
            tracker.current(),
            &UserContext::endpoint_only("mume.org:4242")
        );

        tracker.observe_character("Helfric");
        assert!(tracker.reset(Some("other.example:4000")));
        assert_eq!(
            tracker.current(),
            &UserContext::endpoint_only("other.example:4000")
        );

        assert!(tracker.observe_character("Grom"));
        assert!(tracker.clear_character());
        assert!(!tracker.clear_character());
        assert_eq!(
            tracker.current(),
            &UserContext::endpoint_only("other.example:4000")
        );
    }

    #[test]
    fn disconnected_tracker_uses_disconnected_context() {
        let mut tracker = ContextTracker::disconnected();
        assert_eq!(tracker.current(), &UserContext::Disconnected);
        assert!(!tracker.observe_character("Helfric"));
        assert!(!tracker.clear_character());

        assert!(tracker.reset(Some("mume.org:4242")));
        assert_eq!(
            tracker.current(),
            &UserContext::endpoint_only("mume.org:4242")
        );
        assert!(tracker.reset(None));
        assert_eq!(tracker.current(), &UserContext::Disconnected);
        assert!(!tracker.reset(None));
    }
}
