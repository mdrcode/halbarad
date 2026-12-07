//! Common MUD subnegotiation payloads.
//!
//! The codec/session expose raw `Subnegotiation` events. These helpers decode the
//! payloads used most often by MUD servers.

pub mod naws {
    /// Window size carried by the NAWS option.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Naws {
        pub width: u16,
        pub height: u16,
    }

    impl Naws {
        pub fn new(width: u16, height: u16) -> Self {
            Self { width, height }
        }

        pub fn encode(self) -> Vec<u8> {
            let mut payload = Vec::with_capacity(4);
            payload.extend_from_slice(&self.width.to_be_bytes());
            payload.extend_from_slice(&self.height.to_be_bytes());
            payload
        }

        pub fn decode(payload: &[u8]) -> Option<Self> {
            if payload.len() < 4 {
                return None;
            }
            Some(Self {
                width: u16::from_be_bytes([payload[0], payload[1]]),
                height: u16::from_be_bytes([payload[2], payload[3]]),
            })
        }
    }
}

pub mod ttype {
    pub const IS: u8 = 0;
    pub const SEND: u8 = 1;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum TerminalType {
        Is(Vec<u8>),
        Send,
    }

    pub fn parse(payload: &[u8]) -> Option<TerminalType> {
        let (command, rest) = payload.split_first()?;
        match *command {
            IS => Some(TerminalType::Is(rest.to_vec())),
            SEND => Some(TerminalType::Send),
            _ => None,
        }
    }

    pub fn encode_is(terminal_type: &str) -> Vec<u8> {
        let mut payload = Vec::with_capacity(1 + terminal_type.len());
        payload.push(IS);
        payload.extend_from_slice(terminal_type.as_bytes());
        payload
    }

    pub fn encode_send() -> Vec<u8> {
        vec![SEND]
    }
}

pub mod gmcp {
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
}

pub mod msdp {
    pub const VAR: u8 = 1;
    pub const VAL: u8 = 2;
    pub const TABLE_OPEN: u8 = 3;
    pub const TABLE_CLOSE: u8 = 4;
    pub const ARRAY_OPEN: u8 = 5;
    pub const ARRAY_CLOSE: u8 = 6;

    pub fn request(variable: &str) -> Vec<u8> {
        let mut payload = Vec::with_capacity(1 + variable.len());
        payload.push(VAR);
        payload.extend_from_slice(variable.as_bytes());
        payload
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn naws_round_trip() {
        let naws = naws::Naws::new(132, 43);
        assert_eq!(naws::Naws::decode(&naws.encode()), Some(naws));
        assert_eq!(naws::Naws::decode(&[0, 80]), None);
    }

    #[test]
    fn ttype_round_trip() {
        assert_eq!(
            ttype::parse(&ttype::encode_is("HALBARAD")),
            Some(ttype::TerminalType::Is(b"HALBARAD".to_vec()))
        );
        assert_eq!(
            ttype::parse(&ttype::encode_send()),
            Some(ttype::TerminalType::Send)
        );
    }

    #[test]
    fn gmcp_splits_package_and_json() {
        let message = gmcp::parse(b"Char.Vitals {\"hp\":100}").unwrap();
        assert_eq!(message.package, "Char.Vitals");
        assert_eq!(message.json, "{\"hp\":100}");
    }
}
