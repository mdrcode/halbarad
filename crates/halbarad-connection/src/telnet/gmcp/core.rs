//! GMCP Core package messages.

pub const HELLO: &str = "Core.Hello";
pub const GOODBYE: &str = "Core.Goodbye";
pub const SUPPORTED_PACKAGES: &[&str] = &["Core 1"];

pub fn hello(version: &str) -> String {
    format!("Core.Hello {{\"Client\":\"Halbarad\",\"Version\":\"{version}\"}}")
}

pub fn supports_set() -> String {
    let packages = SUPPORTED_PACKAGES
        .iter()
        .map(|package| format!("\"{package}\""))
        .collect::<Vec<_>>()
        .join(",");
    format!("Core.Supports.Set [{packages}]")
}

pub fn handshake(version: &str) -> [String; 2] {
    [hello(version), supports_set()]
}

pub fn goodbye_reason(json: &str) -> Option<String> {
    super::parse_json_string(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_core_handshake() {
        assert_eq!(
            handshake("1.2.3"),
            [
                "Core.Hello {\"Client\":\"Halbarad\",\"Version\":\"1.2.3\"}".to_owned(),
                "Core.Supports.Set [\"Core 1\"]".to_owned()
            ]
        );
    }

    #[test]
    fn decodes_goodbye_reason() {
        assert_eq!(
            goodbye_reason("\"Goodbye, adventurer\""),
            Some("Goodbye, adventurer".to_owned())
        );
    }
}
