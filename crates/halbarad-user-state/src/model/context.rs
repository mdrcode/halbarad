/// Scope for durable user state.
///
/// Every persisted item is keyed by an endpoint and, when known, a character.
/// An endpoint-only context is useful before character identity arrives or for
/// settings shared by every character on a server. The disconnected variant
/// owns the empty/global scope used while no endpoint is active.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum UserContext {
    #[default]
    Disconnected,
    Endpoint {
        endpoint: String,
        character: Option<String>,
    },
}

impl UserContext {
    /// Build an endpoint context; the endpoint is preserved verbatim and the
    /// character is trimmed.
    pub fn new(endpoint: impl AsRef<str>, character: Option<&str>) -> Self {
        let endpoint = endpoint.as_ref().to_owned();
        let character = character
            .map(str::trim)
            .filter(|character| !character.is_empty())
            .map(str::to_owned);
        Self::Endpoint {
            endpoint,
            character,
        }
    }

    /// Build an endpoint-only context.
    pub fn endpoint_only(endpoint: impl AsRef<str>) -> Self {
        Self::new(endpoint, None)
    }

    /// Add or replace the character on an endpoint context.
    pub fn with_character(self, character: impl AsRef<str>) -> Self {
        match self {
            Self::Endpoint { endpoint, .. } => Self::new(endpoint, Some(character.as_ref())),
            Self::Disconnected => Self::Disconnected,
        }
    }

    /// The endpoint string as provided, or `None` while disconnected.
    pub fn endpoint(&self) -> Option<&str> {
        match self {
            Self::Disconnected => None,
            Self::Endpoint { endpoint, .. } => Some(endpoint),
        }
    }

    /// The character identity, or `None` for endpoint-only and disconnected.
    pub fn character(&self) -> Option<&str> {
        match self {
            Self::Disconnected => None,
            Self::Endpoint { character, .. } => character.as_deref(),
        }
    }

    pub fn is_disconnected(&self) -> bool {
        matches!(self, Self::Disconnected)
    }

    #[cfg(test)]
    pub fn is_endpoint_only(&self) -> bool {
        matches!(
            self,
            Self::Endpoint {
                character: None,
                ..
            }
        )
    }

    /// Storage key `(endpoint, character)`; disconnected uses the reserved
    /// empty pair and never collides with a connected endpoint context.
    pub(crate) fn storage_key(&self) -> (&str, &str) {
        match self {
            Self::Disconnected => ("", ""),
            Self::Endpoint {
                endpoint,
                character,
            } => (endpoint, character.as_deref().unwrap_or("")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_endpoint_and_trims_character() {
        let context = UserContext::new(" telnet://mume.org:4242 ", Some(" Helfric "));
        assert_eq!(context.endpoint(), Some(" telnet://mume.org:4242 "));
        assert_eq!(context.character(), Some("Helfric"));
        assert!(!context.is_endpoint_only());
        assert!(!context.is_disconnected());
    }

    #[test]
    fn blank_character_is_endpoint_only() {
        let context = UserContext::endpoint_only("mume.org:4242").with_character("   ");
        assert_eq!(context, UserContext::endpoint_only("mume.org:4242"));
        assert!(context.is_endpoint_only());
    }

    #[test]
    fn disconnected_context_uses_reserved_empty_storage_key() {
        let context = UserContext::Disconnected;
        assert_eq!(context.endpoint(), None);
        assert_eq!(context.character(), None);
        assert!(context.is_disconnected());
        assert!(!context.is_endpoint_only());
        assert_eq!(context.storage_key(), ("", ""));
        assert_eq!(
            context.clone().with_character("Helfric"),
            UserContext::Disconnected
        );
    }
}
