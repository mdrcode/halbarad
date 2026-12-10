//! GMCP payload parsing and Core package support.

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
pub const ROOM_CHARS: Package = Package::new("Room.Chars", 1);
pub const GROUP: Package = Package::new("Group", 1);
pub const COMM_CHANNEL: Package = Package::new("Comm.Channel", 1);

/// Packages advertised by default. Keep in sync with engine parser modules.
pub const DEFAULT_PACKAGES: &[Package] = &[CORE, CHAR, ROOM, ROOM_CHARS, GROUP, COMM_CHANNEL];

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

/// Decode the JSON string body used by messages such as `Core.Goodbye`.
pub fn parse_json_string(json: &str) -> Option<String> {
    let mut chars = json.trim().strip_prefix('"')?.strip_suffix('"')?.chars();
    let mut output = String::new();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            output.push(ch);
            continue;
        }
        match chars.next()? {
            '"' => output.push('"'),
            '\\' => output.push('\\'),
            '/' => output.push('/'),
            'b' => output.push('\u{0008}'),
            'f' => output.push('\u{000c}'),
            'n' => output.push('\n'),
            'r' => output.push('\r'),
            't' => output.push('\t'),
            'u' => {
                let hex = chars.by_ref().take(4).collect::<String>();
                output.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
            }
            _ => return None,
        }
    }
    Some(output)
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
    fn decodes_json_strings() {
        assert_eq!(
            parse_json_string("\"Goodbye, adventurer\""),
            Some("Goodbye, adventurer".to_owned())
        );
        assert_eq!(
            parse_json_string("\"quote: \\\" and newline: \\n\""),
            Some("quote: \" and newline: \n".to_owned())
        );
        assert_eq!(parse_json_string("not a string"), None);
    }
}
