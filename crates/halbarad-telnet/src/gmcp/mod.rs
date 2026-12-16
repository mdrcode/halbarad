//! GMCP payload parsing and package helpers.

pub mod char;
pub mod core;

/// One GMCP package advertised during the Core handshake.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: &'static str,
    pub version: u32,
}

impl Package {
    pub const fn new(name: &'static str, version: u32) -> Self {
        Self { name, version }
    }
}

pub const CORE: Package = Package::new("Core", 1);
pub const CHAR: Package = Package::new("Char", 1);
pub const ROOM: Package = Package::new("Room", 1);

/// Generic packages advertised when no profile supplies a package list.
pub const DEFAULT_PACKAGES: &[Package] = &[CORE, CHAR, ROOM];

/// Outgoing package versions advertised to the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registry {
    packages: Vec<(String, u32)>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            packages: DEFAULT_PACKAGES
                .iter()
                .map(|package| (package.name.to_owned(), package.version))
                .collect(),
        }
    }
}

impl Registry {
    pub fn add(&mut self, package: &str, version: u32) {
        if let Some(existing) = self.packages.iter_mut().find(|(name, _)| name == package) {
            existing.1 = version;
        } else {
            self.packages.push((package.to_owned(), version));
        }
    }

    pub fn remove(&mut self, package: &str) {
        self.packages.retain(|(name, _)| name != package);
    }

    pub fn set<'a>(&mut self, packages: impl IntoIterator<Item = &'a str>) {
        self.packages.clear();
        for package in packages {
            let (name, version) = package
                .split_once(' ')
                .and_then(|(name, version)| version.parse().ok().map(|version| (name, version)))
                .unwrap_or((package, 1));
            self.add(name, version);
        }
    }

    pub fn supports_set(&self) -> String {
        let packages = self
            .packages
            .iter()
            .map(|(name, version)| format!("\"{name} {version}\""))
            .collect::<Vec<_>>()
            .join(",");
        format!("Core.Supports.Set [{packages}]")
    }
}

/// A GMCP package plus its JSON payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GmcpMessage<'a> {
    pub package: &'a str,
    pub json: &'a str,
}

pub fn parse(payload: &[u8]) -> Option<GmcpMessage<'_>> {
    let payload = std::str::from_utf8(payload).ok()?;
    let (package, json) = payload
        .split_once(char::is_whitespace)
        .unwrap_or((payload, ""));
    Some(GmcpMessage { package, json })
}

/// Parse a GMCP JSON payload, warning on malformed JSON.
pub fn parse_json(package: &str, json: &str) -> Option<serde_json::Value> {
    match serde_json::from_str(json) {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(package = %package, %error, "malformed gmcp json");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_package_and_json() {
        let message = parse(b"Char.Vitals {\"hp\":100}").unwrap();
        assert_eq!(message.package, "Char.Vitals");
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
}
