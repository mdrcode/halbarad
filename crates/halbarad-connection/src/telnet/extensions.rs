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
    use std::collections::BTreeMap;

    pub const VAR: u8 = 1;
    pub const VAL: u8 = 2;
    pub const TABLE_OPEN: u8 = 3;
    pub const TABLE_CLOSE: u8 = 4;
    pub const ARRAY_OPEN: u8 = 5;
    pub const ARRAY_CLOSE: u8 = 6;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum MsdpValue {
        Scalar(String),
        Table(BTreeMap<String, MsdpValue>),
        Array(Vec<MsdpValue>),
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Msdp {
        pub variables: BTreeMap<String, MsdpValue>,
    }

    impl Msdp {
        pub fn get(&self, name: &str) -> Option<&MsdpValue> {
            self.variables.get(name)
        }
    }

    pub fn request(variable: &str) -> Vec<u8> {
        let mut payload = Vec::with_capacity(1 + variable.len());
        payload.push(VAR);
        payload.extend_from_slice(variable.as_bytes());
        payload
    }

    /// Parse an MSDP subnegotiation payload into variables, tables, and arrays.
    pub fn parse(payload: &[u8]) -> Option<Msdp> {
        Parser {
            bytes: payload,
            position: 0,
        }
        .parse_message()
    }

    struct Parser<'a> {
        bytes: &'a [u8],
        position: usize,
    }

    impl Parser<'_> {
        fn parse_message(&mut self) -> Option<Msdp> {
            let mut variables = BTreeMap::new();
            while self.position < self.bytes.len() {
                if self.next()? != VAR {
                    return None;
                }
                let name = self.read_text();
                if name.is_empty() || self.next()? != VAL {
                    return None;
                }
                let mut value = self.parse_value()?;
                if self.peek() == Some(VAL) {
                    let mut values = vec![value];
                    while self.peek() == Some(VAL) {
                        self.position += 1;
                        values.push(self.parse_value()?);
                    }
                    value = MsdpValue::Array(values);
                }
                variables.insert(name, value);
            }
            Some(Msdp { variables })
        }

        fn parse_value(&mut self) -> Option<MsdpValue> {
            match self.peek() {
                Some(TABLE_OPEN) => self.parse_table(),
                Some(ARRAY_OPEN) => self.parse_array(),
                _ => Some(MsdpValue::Scalar(self.read_text())),
            }
        }

        fn parse_table(&mut self) -> Option<MsdpValue> {
            self.position += 1;
            let mut entries = BTreeMap::new();
            loop {
                match self.peek() {
                    Some(TABLE_CLOSE) => {
                        self.position += 1;
                        return Some(MsdpValue::Table(entries));
                    }
                    Some(VAR) => {
                        self.position += 1;
                        let name = self.read_text();
                        if name.is_empty() || self.next()? != VAL {
                            return None;
                        }
                        let value = self.parse_value()?;
                        entries.insert(name, value);
                    }
                    _ => return None,
                }
            }
        }

        fn parse_array(&mut self) -> Option<MsdpValue> {
            self.position += 1;
            let mut values = Vec::new();
            loop {
                match self.peek() {
                    Some(ARRAY_CLOSE) => {
                        self.position += 1;
                        return Some(MsdpValue::Array(values));
                    }
                    Some(VAL) => {
                        self.position += 1;
                        values.push(self.parse_value()?);
                    }
                    _ => return None,
                }
            }
        }

        fn peek(&self) -> Option<u8> {
            self.bytes.get(self.position).copied()
        }

        fn next(&mut self) -> Option<u8> {
            let byte = self.peek()?;
            self.position += 1;
            Some(byte)
        }

        fn read_text(&mut self) -> String {
            let start = self.position;
            while let Some(byte) = self.peek() {
                if (VAR..=ARRAY_CLOSE).contains(&byte) {
                    break;
                }
                self.position += 1;
            }
            String::from_utf8_lossy(&self.bytes[start..self.position]).into_owned()
        }
    }
}

pub mod mssp {
    use std::collections::BTreeMap;

    pub const VAR: u8 = 1;
    pub const VAL: u8 = 2;

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Mssp {
        pub variables: BTreeMap<String, Vec<String>>,
    }

    impl Mssp {
        pub fn get(&self, name: &str) -> Option<&[String]> {
            self.variables.get(name).map(Vec::as_slice)
        }
    }

    /// Parse an MSSP subnegotiation payload. Repeated values are preserved in order.
    pub fn parse(payload: &[u8]) -> Option<Mssp> {
        let mut variables: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut position = 0;
        while position < payload.len() {
            if payload[position] != VAR {
                return None;
            }
            position += 1;
            let name_start = position;
            while position < payload.len() && payload[position] != VAR && payload[position] != VAL {
                position += 1;
            }
            let name = String::from_utf8_lossy(&payload[name_start..position]).into_owned();
            if name.is_empty() || position >= payload.len() || payload[position] != VAL {
                return None;
            }
            position += 1;

            let mut values = Vec::new();
            loop {
                let start = position;
                while position < payload.len()
                    && payload[position] != VAR
                    && payload[position] != VAL
                {
                    position += 1;
                }
                values.push(String::from_utf8_lossy(&payload[start..position]).into_owned());
                if position >= payload.len() || payload[position] != VAL {
                    break;
                }
                position += 1;
            }
            variables.entry(name).or_default().extend(values);
        }
        Some(Mssp { variables })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use msdp::MsdpValue;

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

    #[test]
    fn parses_mssp_with_repeated_values() {
        let payload = [
            mssp::VAR,
            b'P',
            b'O',
            b'R',
            b'T',
            mssp::VAL,
            b'8',
            b'0',
            mssp::VAL,
            b'2',
            b'3',
            mssp::VAR,
            b'N',
            b'A',
            b'M',
            b'E',
            mssp::VAL,
            b'H',
            b'a',
            b'l',
        ];
        let message = mssp::parse(&payload).unwrap();
        assert_eq!(
            message.get("PORT"),
            Some(["80".to_owned(), "23".to_owned()].as_slice())
        );
        assert_eq!(message.get("NAME"), Some(["Hal".to_owned()].as_slice()));
    }

    #[test]
    fn parses_msdp_tables_and_arrays() {
        let mut payload = vec![
            msdp::VAR,
            b'R',
            b'O',
            b'O',
            b'M',
            msdp::VAL,
            msdp::TABLE_OPEN,
            msdp::VAR,
            b'V',
            b'N',
            b'U',
            b'M',
            msdp::VAL,
            b'6',
            b'0',
            b'0',
            b'8',
            msdp::VAR,
            b'N',
            b'A',
            b'M',
            b'E',
            msdp::VAL,
            b'f',
            b'o',
            b'r',
            b'e',
            b's',
            b't',
            msdp::TABLE_CLOSE,
        ];
        let message = msdp::parse(&payload).unwrap();
        let Some(MsdpValue::Table(room)) = message.get("ROOM") else {
            panic!("expected ROOM table");
        };
        assert_eq!(
            room.get("VNUM"),
            Some(&MsdpValue::Scalar("6008".to_owned()))
        );
        assert_eq!(
            room.get("NAME"),
            Some(&MsdpValue::Scalar("forest".to_owned()))
        );

        payload = vec![
            msdp::VAR,
            b'C',
            b'O',
            b'M',
            b'M',
            b'A',
            b'N',
            b'D',
            b'S',
            msdp::VAL,
            msdp::ARRAY_OPEN,
            msdp::VAL,
            b'L',
            b'I',
            b'S',
            b'T',
            msdp::VAL,
            b'S',
            b'E',
            b'N',
            b'D',
            msdp::ARRAY_CLOSE,
        ];
        let message = msdp::parse(&payload).unwrap();
        assert_eq!(
            message.get("COMMANDS"),
            Some(&MsdpValue::Array(vec![
                MsdpValue::Scalar("LIST".to_owned()),
                MsdpValue::Scalar("SEND".to_owned()),
            ]))
        );
    }

    #[test]
    fn parses_msdp_value_lists() {
        let payload = [
            msdp::VAR,
            b'R',
            b'E',
            b'P',
            b'O',
            b'R',
            b'T',
            msdp::VAL,
            b'H',
            b'E',
            b'A',
            b'L',
            b'T',
            b'H',
            msdp::VAL,
            b'M',
            b'A',
            b'N',
            b'A',
        ];
        let message = msdp::parse(&payload).unwrap();
        assert_eq!(
            message.get("REPORT"),
            Some(&MsdpValue::Array(vec![
                MsdpValue::Scalar("HEALTH".to_owned()),
                MsdpValue::Scalar("MANA".to_owned()),
            ]))
        );
    }

    #[test]
    fn rejects_malformed_msdp() {
        assert!(msdp::parse(&[msdp::VAR, b'R', b'O', b'O', b'M']).is_none());
        assert!(msdp::parse(&[msdp::VAR, b'R', msdp::VAL, msdp::TABLE_OPEN]).is_none());
    }
}
