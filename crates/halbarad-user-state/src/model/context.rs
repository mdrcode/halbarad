/// Scope for durable user state.
///
/// Every persisted item is keyed by an endpoint and, when known, a character.
/// An endpoint-only context is useful before character identity arrives or for
/// settings shared by every character on a server.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UserContext {
    endpoint: String,
    character: Option<String>,
}

impl UserContext {
    /// Build a context; the endpoint is preserved verbatim and the character
    /// is trimmed.
    pub fn new(endpoint: impl AsRef<str>, character: Option<&str>) -> Self {
        let endpoint = endpoint.as_ref().to_owned();
        let character = character
            .map(str::trim)
            .filter(|character| !character.is_empty())
            .map(str::to_owned);
        Self {
            endpoint,
            character,
        }
    }

    /// Build an endpoint-only context.
    pub fn endpoint_only(endpoint: impl AsRef<str>) -> Self {
        Self::new(endpoint, None)
    }

    /// Add or replace the character on this context.
    pub fn with_character(self, character: impl AsRef<str>) -> Self {
        Self::new(self.endpoint, Some(character.as_ref()))
    }

    /// The endpoint string as provided.
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// The character identity, or `None` for endpoint-only state.
    pub fn character(&self) -> Option<&str> {
        self.character.as_deref()
    }

    pub fn is_endpoint_only(&self) -> bool {
        self.character.is_none()
    }

    pub(crate) fn storage_character(&self) -> &str {
        self.character.as_deref().unwrap_or("")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_endpoint_and_trims_character() {
        let context = UserContext::new(" telnet://mume.org:4242 ", Some(" Helfric "));
        assert_eq!(context.endpoint(), " telnet://mume.org:4242 ");
        assert_eq!(context.character(), Some("Helfric"));
        assert!(!context.is_endpoint_only());
    }

    #[test]
    fn blank_character_is_endpoint_only() {
        let context = UserContext::endpoint_only("mume.org:4242").with_character("   ");
        assert_eq!(context, UserContext::endpoint_only("mume.org:4242"));
        assert!(context.is_endpoint_only());
    }
}
