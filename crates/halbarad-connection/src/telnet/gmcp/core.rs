//! GMCP Core package messages.

pub const HELLO: &str = "Core.Hello";
pub const GOODBYE: &str = "Core.Goodbye";
pub const KEEPALIVE: &str = "Core.KeepAlive";

pub fn hello(version: &str) -> String {
    format!("Core.Hello {{\"Client\":\"Halbarad\",\"Version\":\"{version}\"}}")
}

pub fn handshake(version: &str, registry: &super::Registry) -> [String; 2] {
    [hello(version), registry.supports_set()]
}

pub fn goodbye_reason(json: &str) -> Option<String> {
    super::parse_json_string(json)
}

pub fn keepalive() -> String {
    KEEPALIVE.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_core_handshake() {
        assert_eq!(
            handshake("1.2.3", &super::super::Registry::default()),
            [
                "Core.Hello {\"Client\":\"Halbarad\",\"Version\":\"1.2.3\"}".to_owned(),
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room.Chars 1\",\"Group 1\",\"Comm.Channel 1\"]".to_owned()
            ]
        );
    }

    #[test]
    fn registry_supports_add_remove_and_set() {
        let mut registry = super::super::Registry::default();
        registry.add("Room", 2);
        assert!(registry.supports_set().contains("\"Room 2\""));
        registry.remove("Char");
        assert!(!registry.supports_set().contains("\"Char 1\""));
        registry.set(["Core 1", "Comm.Channel 1"]);
        assert_eq!(
            registry.supports_set(),
            "Core.Supports.Set [\"Core 1\",\"Comm.Channel 1\"]"
        );
    }

    #[test]
    fn builds_liveness_message() {
        assert_eq!(keepalive(), "Core.KeepAlive");
    }

    #[test]
    fn decodes_goodbye_reason() {
        assert_eq!(
            goodbye_reason("\"Goodbye, adventurer\""),
            Some("Goodbye, adventurer".to_owned())
        );
    }
}
