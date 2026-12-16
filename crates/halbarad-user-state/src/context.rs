use crate::UserContext;

/// A component that reacts to the active endpoint/character context.
pub trait ContextAware {
    /// Update the active context. `None` means disconnected or no endpoint yet.
    fn context_changed(&mut self, context: Option<&UserContext>);
}

/// Tracks the active endpoint and character for user-state persistence.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextTracker {
    current: Option<UserContext>,
}

impl ContextTracker {
    pub fn new(endpoint: &str) -> Self {
        Self {
            current: Some(UserContext::endpoint_only(endpoint)),
        }
    }

    pub fn disconnected() -> Self {
        Self { current: None }
    }

    pub fn current(&self) -> Option<&UserContext> {
        self.current.as_ref()
    }

    /// Update the tracked character; returns whether the active context changed.
    pub fn observe_character(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let Some(current) = self.current.as_mut() else {
            return false;
        };
        let next = current.clone().with_character(name);
        if next == *current {
            return false;
        }
        *current = next;
        true
    }

    /// Switch to a new endpoint, clearing any previous character identity.
    pub fn set_endpoint(&mut self, endpoint: &str) {
        self.current = Some(UserContext::endpoint_only(endpoint));
    }

    /// Keep the current endpoint but forget the character identity.
    /// Returns whether the active context changed.
    pub fn clear_character(&mut self) -> bool {
        let Some(current) = self.current.as_mut() else {
            return false;
        };
        let changed = current.character().is_some();
        let endpoint = current.endpoint().to_owned();
        *current = UserContext::endpoint_only(endpoint);
        changed
    }

    /// Clear the active endpoint and character for a disconnected shell.
    /// Returns whether a context was previously active.
    pub fn disconnect(&mut self) -> bool {
        self.current.take().is_some()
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
            Some(&UserContext::endpoint_only(" telnet://mume.org:4242 "))
        );

        assert!(tracker.observe_character(" Helfric "));
        assert_eq!(
            tracker.current(),
            Some(&UserContext::endpoint_only(" telnet://mume.org:4242 ").with_character("Helfric"))
        );
        assert!(!tracker.observe_character("Helfric"));

        assert!(!tracker.observe_character("   "));
        assert_eq!(
            tracker.current().and_then(UserContext::character),
            Some("Helfric")
        );
    }

    #[test]
    fn endpoint_changes_and_disconnects_clear_character() {
        let mut tracker = ContextTracker::new("mume.org:4242");
        tracker.observe_character("Helfric");

        tracker.set_endpoint("other.example:4000");
        assert_eq!(
            tracker.current(),
            Some(&UserContext::endpoint_only("other.example:4000"))
        );

        assert!(tracker.observe_character("Grom"));
        assert!(tracker.clear_character());
        assert!(!tracker.clear_character());
        assert_eq!(
            tracker.current(),
            Some(&UserContext::endpoint_only("other.example:4000"))
        );
    }

    #[test]
    fn disconnected_tracker_has_no_active_context() {
        let mut tracker = ContextTracker::disconnected();
        assert_eq!(tracker.current(), None);
        assert!(!tracker.observe_character("Helfric"));
        assert!(!tracker.clear_character());
        assert!(!tracker.disconnect());

        tracker.set_endpoint("mume.org:4242");
        assert_eq!(
            tracker.current(),
            Some(&UserContext::endpoint_only("mume.org:4242"))
        );
        assert!(tracker.disconnect());
        assert_eq!(tracker.current(), None);
    }
}
