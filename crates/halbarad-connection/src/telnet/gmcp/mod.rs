//! GMCP payload parsing and Core package support.

pub mod core;
pub mod trace;

/// Outgoing package versions advertised to the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registry {
    packages: Vec<(String, u32)>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            packages: vec![
                ("Core".to_owned(), 1),
                ("Char".to_owned(), 1),
                ("Room.Chars".to_owned(), 1),
                ("Group".to_owned(), 1),
                ("Comm.Channel".to_owned(), 1),
            ],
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
