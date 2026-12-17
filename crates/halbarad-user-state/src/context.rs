use crate::UserContext;

/// A component that reacts to the active endpoint/character context.
pub trait ContextAware {
    /// Update the active context.
    fn context_changed(&mut self, context: &UserContext);
}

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

    /// Switch to a new endpoint, clearing any previous character identity.
    pub fn set_endpoint(&mut self, endpoint: &str) {
        self.current = UserContext::endpoint_only(endpoint);
    }

    /// Keep the current endpoint but forget the character identity.
    /// Returns whether the active context changed.
    pub fn clear_character(&mut self) -> bool {
        let UserContext::Endpoint { character, .. } = &mut self.current else {
            return false;
        };
        character.take().is_some()
    }

    /// Clear the active endpoint and character for a disconnected shell.
    /// Returns whether a context was previously active.
    pub fn disconnect(&mut self) -> bool {
        if self.current.is_disconnected() {
            return false;
        }
        self.current = UserContext::Disconnected;
        true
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
    fn endpoint_changes_and_disconnects_clear_character() {
        let mut tracker = ContextTracker::new("mume.org:4242");
        tracker.observe_character("Helfric");

        tracker.set_endpoint("other.example:4000");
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
        assert!(!tracker.disconnect());

        tracker.set_endpoint("mume.org:4242");
        assert_eq!(
            tracker.current(),
            &UserContext::endpoint_only("mume.org:4242")
        );
        assert!(tracker.disconnect());
        assert_eq!(tracker.current(), &UserContext::Disconnected);
    }
}
