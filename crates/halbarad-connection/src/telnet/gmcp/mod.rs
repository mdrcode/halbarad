//! GMCP payload parsing and Core package support.

pub mod core;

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
