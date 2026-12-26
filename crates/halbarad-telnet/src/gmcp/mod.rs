//! GMCP payload parsing and module helpers.

pub mod char;
pub mod core;

/// One GMCP module advertised during the Core handshake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Module {
    pub name: &'static str,
    pub version: u32,
}

impl Module {
    pub const fn new(name: &'static str, version: u32) -> Self {
        Self { name, version }
    }
}

pub const CORE: Module = Module::new("Core", 1);
pub const CHAR: Module = Module::new("Char", 1);
pub const ROOM: Module = Module::new("Room", 1);

/// Generic modules advertised when no profile supplies a module list.
pub const DEFAULT_MODULES: &[Module] = &[CORE, CHAR, ROOM];

/// Outgoing module versions advertised to the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registry {
    modules: Vec<(String, u32)>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            modules: DEFAULT_MODULES
                .iter()
                .map(|module| (module.name.to_owned(), module.version))
                .collect(),
        }
    }
}

impl Registry {
    fn add(&mut self, module: &str, version: u32) {
        if let Some(existing) = self.modules.iter_mut().find(|(name, _)| name == module) {
            existing.1 = version;
        } else {
            self.modules.push((module.to_owned(), version));
        }
    }

    pub fn set<'a>(&mut self, modules: impl IntoIterator<Item = &'a str>) {
        self.modules.clear();
        for module in modules {
            let (name, version) = module
                .split_once(' ')
                .and_then(|(name, version)| version.parse().ok().map(|version| (name, version)))
                .unwrap_or((module, 1));
            self.add(name, version);
        }
    }

    pub fn specs(&self) -> Vec<String> {
        self.modules
            .iter()
            .map(|(name, version)| format!("{name} {version}"))
            .collect()
    }

    pub fn supports_set(&self) -> String {
        crate::gmcp::core::supports_set(&self.specs())
    }
}

/// A GMCP module plus its JSON payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GmcpMessage<'a> {
    pub module: &'a str,
    pub json: &'a str,
}

pub fn parse(payload: &[u8]) -> Option<GmcpMessage<'_>> {
    let payload = std::str::from_utf8(payload).ok()?;
    let (module, json) = payload
        .split_once(char::is_whitespace)
        .unwrap_or((payload, ""));
    Some(GmcpMessage { module, json })
}

/// Parse a GMCP JSON payload, warning on malformed JSON.
pub fn parse_json(module: &str, json: &str) -> Option<serde_json::Value> {
    match serde_json::from_str(json) {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(module = %module, %error, "malformed gmcp json");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_module_and_json() {
        let message = parse(b"Char.Vitals {\"hp\":100}").unwrap();
        assert_eq!(message.module, "Char.Vitals");
        assert_eq!(message.json, "{\"hp\":100}");
    }

    #[test]
    fn parses_json_and_rejects_malformed_payloads() {
        assert_eq!(
            parse_json("Core.Goodbye", "\"Goodbye, adventurer\""),
            Some(serde_json::json!("Goodbye, adventurer"))
        );
        assert_eq!(
            parse_json("Char.Name", r#"{"name":"Helfric"}"#),
            Some(serde_json::json!({ "name": "Helfric" }))
        );
        assert!(parse_json("Char.Name", "{not json").is_none());
    }

    #[test]
    fn registry_adds_and_sets_modules() {
        let mut registry = Registry::default();
        registry.add("Room", 2);
        assert!(registry.supports_set().contains("\"Room 2\""));
        registry.set(["Core 1", "Comm.Channel 1"]);
        assert_eq!(
            registry.supports_set(),
            "Core.Supports.Set [\"Core 1\",\"Comm.Channel 1\"]"
        );
    }
}
