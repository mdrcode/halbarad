//! GMCP Core package messages.

use serde_json::Value;

pub const HELLO: &str = "Core.Hello";
pub const GOODBYE: &str = "Core.Goodbye";
pub const KEEPALIVE: &str = "Core.KeepAlive";

pub fn hello(version: &str) -> String {
    format!("Core.Hello {{\"Client\":\"Halbarad\",\"Version\":\"{version}\"}}")
}

pub fn handshake(version: &str, registry: &super::Registry) -> [String; 2] {
    [hello(version), registry.supports_set()]
}

pub fn goodbye_reason(raw: &str, json: Option<&Value>) -> Option<String> {
    if raw.trim().is_empty() {
        return None;
    }
    match json? {
        Value::String(reason) => Some(reason.clone()),
        _ => {
            tracing::warn!(
                package = GOODBYE,
                "gmcp Core.Goodbye payload is not a string"
            );
            None
        }
    }
}

pub fn keepalive() -> String {
    KEEPALIVE.to_owned()
}

pub fn supports_add(packages: &[super::Package]) -> String {
    let packages = packages
        .iter()
        .map(|package| format!("\"{} {}\"", package.name, package.version))
        .collect::<Vec<_>>()
        .join(",");
    format!("Core.Supports.Add [{packages}]")
}

pub fn supports_add_names(names: &[&str]) -> String {
    let packages = names
        .iter()
        .map(|name| format!("\"{name} 1\""))
        .collect::<Vec<_>>()
        .join(",");
    format!("Core.Supports.Add [{packages}]")
}

pub fn supports_remove(names: &[&str]) -> String {
    let names = names
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(",");
    format!("Core.Supports.Remove [{names}]")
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
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\"]".to_owned()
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
    fn builds_dynamic_support_messages() {
        assert_eq!(
            supports_add(&[super::super::ROOM]),
            "Core.Supports.Add [\"Room 1\"]"
        );
        assert_eq!(
            supports_add_names(&["Room", "Custom.Module"]),
            "Core.Supports.Add [\"Room 1\",\"Custom.Module 1\"]"
        );
        assert_eq!(
            supports_remove(&["Room", "Room.Chars"]),
            "Core.Supports.Remove [\"Room\",\"Room.Chars\"]"
        );
    }

    #[test]
    fn builds_liveness_message() {
        assert_eq!(keepalive(), "Core.KeepAlive");
    }

    #[test]
    fn decodes_goodbye_reason() {
        let raw = "\"Goodbye, adventurer\"";
        let json = super::super::parse_json(GOODBYE, raw);
        assert_eq!(
            goodbye_reason(raw, json.as_ref()),
            Some("Goodbye, adventurer".to_owned())
        );
    }
}
