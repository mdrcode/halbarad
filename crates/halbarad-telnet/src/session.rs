use std::collections::BTreeSet;

use super::TelnetCodec;
use super::charset::{self, CharsetMessage};
use super::codec::{
    OutboundFrame, TelnetEvent, encode_data, encode_negotiation, encode_subnegotiation,
};
use super::encoding::CharacterEncoding;
use super::extensions::naws::Naws;
use super::extensions::ttype;
use super::gmcp;
use super::mccp::MccpDecoder;
use super::protocol::{Negotiation, TelnetOption};

/// Session policy for initial option offers and terminal metadata.
#[derive(Clone, Debug)]
pub struct SessionConfig {
    pub terminal_type: String,
    pub window_size: Naws,
    pub charset: CharacterEncoding,
    pub offer_local: BTreeSet<TelnetOption>,
    pub offer_remote: BTreeSet<TelnetOption>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            terminal_type: "HALBARAD".to_owned(),
            window_size: Naws::new(80, 24),
            charset: CharacterEncoding::Utf8,
            offer_local: [
                TelnetOption::SuppressGoAhead,
                TelnetOption::TerminalType,
                TelnetOption::Naws,
                TelnetOption::Charset,
            ]
            .into_iter()
            .collect(),
            offer_remote: [
                TelnetOption::SuppressGoAhead,
                TelnetOption::Gmcp,
                TelnetOption::Msdp,
                TelnetOption::Mssp,
                TelnetOption::Mccp2,
                TelnetOption::Mccp3,
            ]
            .into_iter()
            .collect(),
        }
    }
}

/// Stateful Telnet negotiation session.
///
/// The session responds to option requests, auto-answers terminal-type queries,
/// sends NAWS updates, and preserves unknown subnegotiations for the application.
pub struct TelnetSession {
    codec: TelnetCodec,
    config: SessionConfig,
    started: bool,
    local_enabled: BTreeSet<TelnetOption>,
    remote_enabled: BTreeSet<TelnetOption>,
    local_offered: BTreeSet<TelnetOption>,
    remote_offered: BTreeSet<TelnetOption>,
    compression: Option<MccpDecoder>,
    compression_option: Option<TelnetOption>,
    outgoing_mccp3: bool,
    charset: CharacterEncoding,
    charset_pending: bool,
    gmcp: gmcp::Registry,
}

impl TelnetSession {
    pub fn new(config: SessionConfig) -> Self {
        Self {
            codec: TelnetCodec::new(),
            config,
            started: false,
            local_enabled: BTreeSet::new(),
            remote_enabled: BTreeSet::new(),
            local_offered: BTreeSet::new(),
            remote_offered: BTreeSet::new(),
            compression: None,
            compression_option: None,
            outgoing_mccp3: false,
            charset: CharacterEncoding::Utf8,
            charset_pending: false,
            gmcp: gmcp::Registry::default(),
        }
    }

    /// Replace the modules advertised in the initial GMCP handshake.
    pub fn set_gmcp_modules(&mut self, modules: &[String]) {
        self.gmcp.set(modules.iter().map(String::as_str));
    }

    pub fn compression_active(&self) -> bool {
        self.compression.is_some()
    }

    pub fn outgoing_mccp3_active(&self) -> bool {
        self.outgoing_mccp3
    }

    pub fn config(&self) -> &SessionConfig {
        &self.config
    }

    pub fn charset(&self) -> CharacterEncoding {
        self.charset
    }

    pub fn local_enabled(&self) -> &BTreeSet<TelnetOption> {
        &self.local_enabled
    }

    pub fn remote_enabled(&self) -> &BTreeSet<TelnetOption> {
        &self.remote_enabled
    }

    /// Emit the initial option offers exactly once.
    pub fn start(&mut self) -> Vec<TelnetEvent> {
        if self.started {
            return Vec::new();
        }
        self.started = true;

        let mut events = Vec::new();
        for option in self.config.offer_local.iter().copied() {
            self.local_offered.insert(option);
            send_negotiation(Negotiation::Will, option, &mut events);
        }
        for option in self.config.offer_remote.iter().copied() {
            self.remote_offered.insert(option);
            send_negotiation(Negotiation::Do, option, &mut events);
        }
        events
    }

    pub fn set_terminal_type(&mut self, terminal_type: impl Into<String>) {
        self.config.terminal_type = terminal_type.into();
    }

    pub fn set_window_size(&mut self, width: u16, height: u16) -> Vec<TelnetEvent> {
        self.config.window_size = Naws::new(width, height);
        if self.local_enabled.contains(&TelnetOption::Naws) {
            let mut events = Vec::new();
            send_subnegotiation(
                TelnetOption::Naws,
                &self.config.window_size.encode(),
                &mut events,
            );
            return events;
        }
        Vec::new()
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<TelnetEvent> {
        let mut events = Vec::new();
        for &byte in bytes {
            if let Some(decoder) = self.compression.as_mut() {
                let mut decompressed = Vec::new();
                let option = self.compression_option.unwrap_or(TelnetOption::Mccp2);
                let result = decoder.feed(&[byte], &mut decompressed);
                let finished = decoder.is_finished();
                if let Err(error) = result {
                    self.compression = None;
                    self.compression_option = None;
                    self.remote_enabled.remove(&TelnetOption::Mccp2);
                    self.remote_offered.remove(&TelnetOption::Mccp2);
                    send_negotiation(Negotiation::Dont, TelnetOption::Mccp2, &mut events);
                    events.push(TelnetEvent::Error(format!(
                        "MCCP decompression failed: {error}"
                    )));
                    continue;
                }
                for byte in decompressed {
                    self.feed_plain_byte(byte, &mut events);
                }
                if finished {
                    self.stop_compression(option, &mut events);
                }
            } else {
                self.feed_plain_byte(byte, &mut events);
            }
        }
        self.codec.flush(&mut events);
        events
    }

    fn feed_plain_byte(&mut self, byte: u8, events: &mut Vec<TelnetEvent>) {
        let mut raw = Vec::new();
        self.codec.feed_one(byte, &mut raw);
        for event in raw {
            match event {
                TelnetEvent::Negotiation { command, option } => {
                    self.handle_negotiation(command, option, events);
                }
                TelnetEvent::Subnegotiation { option, payload } => {
                    if option == TelnetOption::Mccp2 {
                        if self.compression.is_none() {
                            self.start_compression(option, events);
                        }
                    } else {
                        self.handle_subnegotiation(option, &payload, events);
                    }
                }
                other => events.push(other),
            }
        }
    }

    fn start_compression(&mut self, option: TelnetOption, events: &mut Vec<TelnetEvent>) {
        self.compression = Some(MccpDecoder::new());
        self.compression_option = Some(option);
        events.push(TelnetEvent::Compression {
            enabled: true,
            option,
        });
    }

    fn stop_compression(&mut self, option: TelnetOption, events: &mut Vec<TelnetEvent>) {
        if self.compression.take().is_some() {
            self.compression_option = None;
            events.push(TelnetEvent::Compression {
                enabled: false,
                option,
            });
        }
    }

    pub fn encode_client_data(&self, bytes: &[u8]) -> Vec<u8> {
        let mut output = Vec::new();
        encode_data(bytes, &mut output);
        output
    }

    fn handle_negotiation(
        &mut self,
        command: Negotiation,
        option: TelnetOption,
        events: &mut Vec<TelnetEvent>,
    ) {
        if option == TelnetOption::Gmcp {
            tracing::trace!(
                direction = "in",
                command = ?command,
                option = option.name(),
                "gmcp negotiation"
            );
        }
        if option == TelnetOption::Echo {
            self.handle_echo(command, events);
            return;
        }
        if option == TelnetOption::Mccp3 {
            self.handle_mccp3(command, events);
            return;
        }
        if option == TelnetOption::Charset {
            self.handle_charset_negotiation(command, events);
            return;
        }

        match command {
            Negotiation::Do => {
                if self.config.offer_local.contains(&option) {
                    if self.local_enabled.insert(option) {
                        if !self.local_offered.contains(&option) {
                            self.local_offered.insert(option);
                            send_negotiation(Negotiation::Will, option, events);
                        }
                        if option == TelnetOption::Naws {
                            send_subnegotiation(
                                TelnetOption::Naws,
                                &self.config.window_size.encode(),
                                events,
                            );
                        }
                    }
                } else {
                    self.local_enabled.remove(&option);
                    self.local_offered.remove(&option);
                    send_negotiation(Negotiation::Wont, option, events);
                }
            }
            Negotiation::Dont => {
                let was_enabled = self.local_enabled.remove(&option);
                self.local_offered.remove(&option);
                if was_enabled {
                    send_negotiation(Negotiation::Wont, option, events);
                }
            }
            Negotiation::Will => {
                if self.config.offer_remote.contains(&option) {
                    let newly_enabled = self.remote_enabled.insert(option);
                    // A proxy can reset its user-side Telnet state after our initial
                    // offer, so acknowledge every WILL rather than only the first.
                    self.remote_offered.insert(option);
                    send_negotiation(Negotiation::Do, option, events);
                    if option == TelnetOption::Gmcp {
                        let advertised_specs = send_gmcp_handshake(&self.gmcp, events);
                        if newly_enabled {
                            events.push(TelnetEvent::GmcpReady { advertised_specs });
                        }
                    }
                    if newly_enabled && option == TelnetOption::SuppressGoAhead {
                        self.emit_echo_mode(events);
                    }
                } else {
                    self.remote_enabled.remove(&option);
                    self.remote_offered.remove(&option);
                    send_negotiation(Negotiation::Dont, option, events);
                }
            }
            Negotiation::Wont => {
                let was_enabled = self.remote_enabled.remove(&option);
                self.remote_offered.remove(&option);
                if was_enabled && option == TelnetOption::SuppressGoAhead {
                    self.emit_echo_mode(events);
                }
                if was_enabled && option == TelnetOption::Gmcp {
                    events.push(TelnetEvent::GmcpDisabled);
                }
                if matches!(option, TelnetOption::Mccp2 | TelnetOption::Mccp3) {
                    self.stop_compression(option, events);
                }
            }
        }
    }

    fn handle_mccp3(&mut self, command: Negotiation, events: &mut Vec<TelnetEvent>) {
        match command {
            Negotiation::Will => {
                if !self.config.offer_remote.contains(&TelnetOption::Mccp3) {
                    send_negotiation(Negotiation::Dont, TelnetOption::Mccp3, events);
                    return;
                }
                self.remote_enabled.insert(TelnetOption::Mccp3);
                let mut bytes = Vec::new();
                let mut frames = Vec::new();
                if !self.remote_offered.contains(&TelnetOption::Mccp3) {
                    self.remote_offered.insert(TelnetOption::Mccp3);
                    frames.push(OutboundFrame::Negotiation {
                        command: Negotiation::Do,
                        option: TelnetOption::Mccp3,
                    });
                    encode_negotiation(Negotiation::Do, TelnetOption::Mccp3, &mut bytes);
                }
                if !self.outgoing_mccp3 {
                    self.outgoing_mccp3 = true;
                    frames.push(OutboundFrame::Subnegotiation {
                        option: TelnetOption::Mccp3,
                        payload: Vec::new(),
                    });
                    encode_subnegotiation(TelnetOption::Mccp3, &[], &mut bytes);
                    if !bytes.is_empty() {
                        events.push(TelnetEvent::Send { frames, bytes });
                    }
                    events.push(TelnetEvent::Compression {
                        enabled: true,
                        option: TelnetOption::Mccp3,
                    });
                } else if !bytes.is_empty() {
                    events.push(TelnetEvent::Send { frames, bytes });
                }
            }
            Negotiation::Wont => {
                self.remote_enabled.remove(&TelnetOption::Mccp3);
                self.remote_offered.remove(&TelnetOption::Mccp3);
                if self.outgoing_mccp3 {
                    self.outgoing_mccp3 = false;
                    events.push(TelnetEvent::Compression {
                        enabled: false,
                        option: TelnetOption::Mccp3,
                    });
                }
            }
            Negotiation::Do | Negotiation::Dont => {
                send_negotiation(Negotiation::Wont, TelnetOption::Mccp3, events);
            }
        }
    }

    fn handle_charset_negotiation(&mut self, command: Negotiation, events: &mut Vec<TelnetEvent>) {
        match command {
            Negotiation::Do => {
                if !self.config.offer_local.contains(&TelnetOption::Charset) {
                    send_negotiation(Negotiation::Wont, TelnetOption::Charset, events);
                    return;
                }
                self.local_enabled.insert(TelnetOption::Charset);
                if !self.local_offered.contains(&TelnetOption::Charset) {
                    self.local_offered.insert(TelnetOption::Charset);
                    send_negotiation(Negotiation::Will, TelnetOption::Charset, events);
                }
                self.request_charset(events);
            }
            Negotiation::Dont => {
                self.local_enabled.remove(&TelnetOption::Charset);
                self.local_offered.remove(&TelnetOption::Charset);
                self.charset_pending = false;
            }
            Negotiation::Will => {
                self.remote_enabled.insert(TelnetOption::Charset);
                if !self.remote_offered.contains(&TelnetOption::Charset) {
                    self.remote_offered.insert(TelnetOption::Charset);
                    send_negotiation(Negotiation::Do, TelnetOption::Charset, events);
                }
            }
            Negotiation::Wont => {
                self.remote_enabled.remove(&TelnetOption::Charset);
                self.remote_offered.remove(&TelnetOption::Charset);
                self.charset_pending = false;
            }
        }
    }

    fn request_charset(&mut self, events: &mut Vec<TelnetEvent>) {
        if self.charset_pending || !self.local_enabled.contains(&TelnetOption::Charset) {
            return;
        }
        let mut preferred = Vec::new();
        for encoding in [
            self.config.charset,
            CharacterEncoding::Utf8,
            CharacterEncoding::Latin1,
            CharacterEncoding::Ascii,
        ] {
            if !preferred.contains(&encoding) {
                preferred.push(encoding);
            }
        }
        send_subnegotiation(TelnetOption::Charset, &charset::request(&preferred), events);
        self.charset_pending = true;
    }

    fn handle_charset_subnegotiation(&mut self, payload: &[u8], events: &mut Vec<TelnetEvent>) {
        match charset::parse(payload) {
            Some(CharsetMessage::Request(names)) => {
                let selected = names.iter().find_map(|name| {
                    CharacterEncoding::from_name(name).map(|encoding| (name, encoding))
                });
                if let Some((name, encoding)) = selected {
                    send_subnegotiation(TelnetOption::Charset, &charset::accepted(name), events);
                    self.set_charset(encoding, events);
                    self.charset_pending = false;
                } else {
                    send_subnegotiation(TelnetOption::Charset, &charset::rejected(), events);
                }
            }
            Some(CharsetMessage::Accepted(name)) => {
                if let Some(encoding) = CharacterEncoding::from_name(&name) {
                    self.set_charset(encoding, events);
                }
                self.charset_pending = false;
            }
            Some(CharsetMessage::Rejected) => {
                self.charset_pending = false;
            }
            None => {}
        }
    }

    fn set_charset(&mut self, encoding: CharacterEncoding, events: &mut Vec<TelnetEvent>) {
        if self.charset != encoding {
            self.charset = encoding;
            events.push(TelnetEvent::Charset { encoding });
        }
    }

    fn handle_echo(&mut self, command: Negotiation, events: &mut Vec<TelnetEvent>) {
        match command {
            Negotiation::Will => {
                let newly_enabled = self.remote_enabled.insert(TelnetOption::Echo);
                if !self.remote_offered.contains(&TelnetOption::Echo) {
                    self.remote_offered.insert(TelnetOption::Echo);
                    send_negotiation(Negotiation::Do, TelnetOption::Echo, events);
                }
                if newly_enabled {
                    self.emit_echo_mode(events);
                }
            }
            Negotiation::Wont => {
                let was_enabled = self.remote_enabled.remove(&TelnetOption::Echo);
                self.remote_offered.remove(&TelnetOption::Echo);
                send_negotiation(Negotiation::Dont, TelnetOption::Echo, events);
                if was_enabled {
                    self.emit_echo_mode(events);
                }
            }
            Negotiation::Do => {
                send_negotiation(Negotiation::Wont, TelnetOption::Echo, events);
            }
            Negotiation::Dont => {}
        }
    }

    fn emit_echo_mode(&self, events: &mut Vec<TelnetEvent>) {
        events.push(TelnetEvent::EchoMode {
            enabled: self.remote_enabled.contains(&TelnetOption::Echo),
            sga: self.remote_enabled.contains(&TelnetOption::SuppressGoAhead),
        });
    }

    fn handle_subnegotiation(
        &mut self,
        option: TelnetOption,
        payload: &[u8],
        events: &mut Vec<TelnetEvent>,
    ) {
        if option == TelnetOption::Charset {
            self.handle_charset_subnegotiation(payload, events);
            return;
        }
        if option == TelnetOption::TerminalType
            && ttype::parse(payload) == Some(ttype::TerminalType::Send)
        {
            send_subnegotiation(
                TelnetOption::TerminalType,
                &ttype::encode_is(&self.config.terminal_type),
                events,
            );
            return;
        }

        events.push(TelnetEvent::Subnegotiation {
            option,
            payload: payload.to_vec(),
        });
    }
}

fn send_negotiation(command: Negotiation, option: TelnetOption, events: &mut Vec<TelnetEvent>) {
    if option == TelnetOption::Gmcp {
        tracing::trace!(
            direction = "out",
            command = ?command,
            option = option.name(),
            "gmcp negotiation"
        );
    }
    let mut bytes = Vec::new();
    encode_negotiation(command, option, &mut bytes);
    events.push(TelnetEvent::Send {
        frames: vec![OutboundFrame::Negotiation { command, option }],
        bytes,
    });
}

fn send_subnegotiation(option: TelnetOption, payload: &[u8], events: &mut Vec<TelnetEvent>) {
    if option == TelnetOption::Gmcp {
        tracing::trace!(
            direction = "out",
            payload = %String::from_utf8_lossy(payload),
            "gmcp payload"
        );
    }
    let mut bytes = Vec::new();
    encode_subnegotiation(option, payload, &mut bytes);
    events.push(TelnetEvent::Send {
        frames: vec![OutboundFrame::Subnegotiation {
            option,
            payload: payload.to_vec(),
        }],
        bytes,
    });
}

fn send_gmcp_handshake(registry: &gmcp::Registry, events: &mut Vec<TelnetEvent>) -> Vec<String> {
    let advertised_specs = registry.specs();
    for payload in gmcp::core::handshake(env!("CARGO_PKG_VERSION"), registry) {
        send_subnegotiation(TelnetOption::Gmcp, payload.as_bytes(), events);
    }
    advertised_specs
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;

    use super::*;
    use crate::extensions::naws::Naws;

    fn compress(input: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(input).unwrap();
        encoder.finish().unwrap()
    }

    fn sent_bytes(events: &[TelnetEvent]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for event in events {
            if let TelnetEvent::Send { bytes: payload, .. } = event {
                bytes.extend_from_slice(payload);
            }
        }
        bytes
    }

    #[test]
    fn outbound_sends_carry_structured_frames() {
        let mut session = TelnetSession::new(SessionConfig::default());
        let events = session.start();
        assert!(events.iter().any(|event| matches!(
            event,
            TelnetEvent::Send { frames, .. }
                if frames.iter().any(|frame| matches!(frame, OutboundFrame::Negotiation { .. }))
        )));
    }

    #[test]
    fn starts_with_common_offers() {
        let mut session = TelnetSession::new(SessionConfig::default());
        let events = session.start();
        let mut codec = TelnetCodec::new();
        let mut decoded = Vec::new();
        codec.feed(&sent_bytes(&events), &mut decoded);

        assert!(decoded.iter().any(|event| matches!(
            event,
            TelnetEvent::Negotiation {
                command: Negotiation::Will,
                option: TelnetOption::Naws
            }
        )));
        assert!(decoded.iter().any(|event| matches!(
            event,
            TelnetEvent::Negotiation {
                command: Negotiation::Will,
                option: TelnetOption::Charset
            }
        )));
        assert!(decoded.iter().any(|event| matches!(
            event,
            TelnetEvent::Negotiation {
                command: Negotiation::Do,
                option: TelnetOption::Gmcp
            }
        )));
        assert!(session.start().is_empty());
    }

    #[test]
    fn requests_charset_after_do() {
        let mut session = TelnetSession::new(SessionConfig::default());
        let events = session.feed(&[crate::protocol::IAC, crate::protocol::DO, 42]);
        let sent = sent_bytes(&events);
        assert!(sent.windows(4).any(|window| {
            window
                == [
                    crate::protocol::IAC,
                    crate::protocol::SB,
                    42,
                    charset::REQUEST,
                ]
        }));
    }

    #[test]
    fn accepts_server_charset_request() {
        let mut session = TelnetSession::new(SessionConfig::default());
        let events = session.feed(&[
            crate::protocol::IAC,
            crate::protocol::SB,
            42,
            charset::REQUEST,
            b';',
            b'L',
            b'a',
            b't',
            b'i',
            b'n',
            b'-',
            b'1',
            crate::protocol::IAC,
            crate::protocol::SE,
        ]);
        let sent = sent_bytes(&events);
        assert!(
            sent.windows(11)
                .any(|window| window == b"\xff\xfa*\x02Latin-1".as_slice())
        );
        assert!(events
            .iter()
            .any(|event| matches!(event, TelnetEvent::Charset { encoding } if *encoding == CharacterEncoding::Latin1)));
        assert_eq!(session.charset(), CharacterEncoding::Latin1);
    }

    #[test]
    fn accepts_naws_and_sends_current_size() {
        let mut session = TelnetSession::new(SessionConfig {
            window_size: Naws::new(120, 40),
            ..SessionConfig::default()
        });
        let events = session.feed(&[255, 253, 31]); // IAC DO NAWS

        assert!(session.local_enabled().contains(&TelnetOption::Naws));
        let mut codec = TelnetCodec::new();
        let mut decoded = Vec::new();
        codec.feed(&sent_bytes(&events), &mut decoded);
        assert!(decoded.iter().any(|event| matches!(
            event,
            TelnetEvent::Subnegotiation {
                option: TelnetOption::Naws,
                payload
            } if payload == &[0, 120, 0, 40]
        )));
    }

    #[test]
    fn refuses_unsupported_local_option() {
        let mut session = TelnetSession::new(SessionConfig::default());
        let events = session.feed(&[255, 253, 200]); // IAC DO 200
        assert!(!session.local_enabled().contains(&TelnetOption::Other(200)));
        assert_eq!(
            sent_bytes(&events),
            [255, 252, 200] // IAC WONT 200
        );
    }

    #[test]
    fn accepts_remote_gmcp() {
        let mut session = TelnetSession::new(SessionConfig::default());
        let events = session.feed(&[255, 251, 201]); // IAC WILL GMCP
        assert!(session.remote_enabled().contains(&TelnetOption::Gmcp));
        let ready = events
            .iter()
            .find_map(|event| match event {
                TelnetEvent::GmcpReady { advertised_specs } => Some(advertised_specs.as_slice()),
                _ => None,
            })
            .expect("gmcp ready");
        assert_eq!(
            ready,
            [
                "Core 1".to_owned(),
                "Char 1".to_owned(),
                "Room 1".to_owned()
            ]
        );

        let mut codec = TelnetCodec::new();
        let mut decoded = Vec::new();
        codec.feed(&sent_bytes(&events), &mut decoded);
        assert!(decoded.iter().any(|event| matches!(
            event,
            TelnetEvent::Negotiation {
                command: Negotiation::Do,
                option: TelnetOption::Gmcp
            }
        )));
        let payloads = decoded
            .iter()
            .filter_map(|event| match event {
                TelnetEvent::Subnegotiation {
                    option: TelnetOption::Gmcp,
                    payload,
                } => Some(payload.as_slice()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            payloads,
            [
                format!(
                    "Core.Hello {{\"Client\":\"Halbarad\",\"Version\":\"{}\"}}",
                    env!("CARGO_PKG_VERSION")
                )
                .as_bytes(),
                b"Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\"]"
            ]
        );
    }

    #[test]
    fn advertises_configured_gmcp_modules() {
        let mut session = TelnetSession::new(SessionConfig::default());
        session.set_gmcp_modules(&["Core 1".to_owned(), "Group 1".to_owned()]);
        let events = session.feed(&[255, 251, 201]); // IAC WILL GMCP
        assert!(events.iter().any(|event| matches!(
            event,
            TelnetEvent::GmcpReady { advertised_specs }
                if advertised_specs == &["Core 1".to_owned(), "Group 1".to_owned()]
        )));

        let mut codec = TelnetCodec::new();
        let mut decoded = Vec::new();
        codec.feed(&sent_bytes(&events), &mut decoded);
        assert!(decoded.iter().any(|event| matches!(
            event,
            TelnetEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload
            } if payload == b"Core.Supports.Set [\"Core 1\",\"Group 1\"]"
        )));
    }

    #[test]
    fn disables_remote_gmcp_on_wont() {
        let mut session = TelnetSession::new(SessionConfig::default());
        assert!(
            session
                .feed(&[255, 251, 201])
                .iter()
                .any(|event| matches!(event, TelnetEvent::GmcpReady { .. }))
        );

        let events = session.feed(&[255, 252, 201]); // IAC WONT GMCP
        assert!(events.contains(&TelnetEvent::GmcpDisabled));
        assert!(!session.remote_enabled().contains(&TelnetOption::Gmcp));
        assert!(session.feed(&[255, 252, 201]).is_empty());

        assert!(
            session
                .feed(&[255, 251, 201])
                .iter()
                .any(|event| matches!(event, TelnetEvent::GmcpReady { .. }))
        );
    }

    #[test]
    fn acknowledges_repeated_gmcp_wills_and_resends_supports() {
        let mut session = TelnetSession::new(SessionConfig::default());
        session.start();
        let first = session.feed(&[255, 251, 201]); // IAC WILL GMCP
        let second = session.feed(&[255, 251, 201]); // duplicate WILL after proxy reset

        let mut codec = TelnetCodec::new();
        let mut decoded = Vec::new();
        codec.feed(&sent_bytes(&first), &mut decoded);
        codec.feed(&sent_bytes(&second), &mut decoded);
        assert_eq!(
            decoded
                .iter()
                .filter(|event| matches!(
                    event,
                    TelnetEvent::Negotiation {
                        command: Negotiation::Do,
                        option: TelnetOption::Gmcp
                    }
                ))
                .count(),
            2
        );
        assert_eq!(
            decoded
                .iter()
                .filter(|event| matches!(
                    event,
                    TelnetEvent::Subnegotiation {
                        option: TelnetOption::Gmcp,
                        payload,
                    } if payload.starts_with(b"Core.Supports.Set")
                ))
                .count(),
            2
        );
    }

    #[test]
    fn negotiates_echo_and_tracks_sga() {
        let mut session = TelnetSession::new(SessionConfig::default());

        let events = session.feed(&[255, 251, 1]); // IAC WILL ECHO
        assert_eq!(sent_bytes(&events), [255, 253, 1]); // IAC DO ECHO
        assert!(events.contains(&TelnetEvent::EchoMode {
            enabled: true,
            sga: false
        }));

        let events = session.feed(&[255, 251, 3]); // IAC WILL SGA
        assert_eq!(sent_bytes(&events), [255, 253, 3]); // IAC DO SGA
        assert!(events.contains(&TelnetEvent::EchoMode {
            enabled: true,
            sga: true
        }));

        let events = session.feed(&[255, 252, 1]); // IAC WONT ECHO
        assert_eq!(sent_bytes(&events), [255, 254, 1]); // IAC DONT ECHO
        assert!(events.contains(&TelnetEvent::EchoMode {
            enabled: false,
            sga: true
        }));

        let events = session.feed(&[255, 252, 3]); // IAC WONT SGA
        assert!(events.contains(&TelnetEvent::EchoMode {
            enabled: false,
            sga: false
        }));
    }

    #[test]
    fn refuses_do_echo() {
        let mut session = TelnetSession::new(SessionConfig::default());
        let events = session.feed(&[255, 253, 1]); // IAC DO ECHO
        assert_eq!(sent_bytes(&events), [255, 252, 1]); // IAC WONT ECHO
    }

    #[test]
    fn answers_terminal_type_send() {
        let mut session = TelnetSession::new(SessionConfig {
            terminal_type: "HALBARAD".to_owned(),
            ..SessionConfig::default()
        });
        session.feed(&[255, 253, 24]); // IAC DO TTYPE
        let events = session.feed(&[
            255, 250, 24, 1, 255, 240, // IAC SB TTYPE SEND IAC SE
        ]);
        let mut codec = TelnetCodec::new();
        let mut decoded = Vec::new();
        codec.feed(&sent_bytes(&events), &mut decoded);
        assert!(decoded.iter().any(|event| matches!(
            event,
            TelnetEvent::Subnegotiation {
                option: TelnetOption::TerminalType,
                payload
            } if payload == b"\0HALBARAD"
        )));
    }

    #[test]
    fn passes_application_data_and_unknown_subnegotiation() {
        let mut session = TelnetSession::new(SessionConfig::default());
        let events = session.feed(&[b'h', b'i', 255, 250, 200, 1, 2, 255, 240]);
        assert_eq!(events[0], TelnetEvent::Data(b"hi".to_vec()));
        assert_eq!(
            events[1],
            TelnetEvent::Subnegotiation {
                option: TelnetOption::Other(200),
                payload: vec![1, 2],
            }
        );
    }

    #[test]
    fn starts_mccp2_and_decompresses_following_bytes() {
        let mut session = TelnetSession::new(SessionConfig::default());
        session.feed(&[255, 251, 86]); // IAC WILL MCCP2

        let compressed = compress(b"hello from mccp\r\n");
        let mut input = vec![255, 250, 86, 255, 240]; // IAC SB MCCP2 IAC SE
        input.extend_from_slice(&compressed);
        let events = session.feed(&input);

        assert!(events.contains(&TelnetEvent::Compression {
            enabled: true,
            option: TelnetOption::Mccp2
        }));
        assert!(events.iter().any(
            |event| matches!(event, TelnetEvent::Data(bytes) if bytes == b"hello from mccp\r\n")
        ));
    }

    #[test]
    fn mccp2_stream_end_returns_to_plain_stream() {
        let mut session = TelnetSession::new(SessionConfig::default());
        session.feed(&[255, 251, 86]); // IAC WILL MCCP2
        let compressed = compress(b"compressed");
        let mut input = vec![255, 250, 86, 255, 240]; // start MCCP2
        input.extend_from_slice(&compressed);

        let events = session.feed(&input);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TelnetEvent::Data(bytes) if bytes == b"compressed"))
        );
        assert!(events.contains(&TelnetEvent::Compression {
            enabled: false,
            option: TelnetOption::Mccp2
        }));

        let events = session.feed(b"after");
        assert!(
            events
                .iter()
                .any(|event| matches!(event, TelnetEvent::Data(bytes) if bytes == b"after"))
        );
    }

    #[test]
    fn accepts_mccp3_and_emits_start_and_stop() {
        let mut session = TelnetSession::new(SessionConfig::default());
        let events = session.feed(&[255, 251, 87]); // IAC WILL MCCP3
        assert_eq!(
            sent_bytes(&events),
            [
                255, 253, 87, // IAC DO MCCP3
                255, 250, 87, 255, 240 // IAC SB MCCP3 IAC SE
            ]
        );
        assert!(events.contains(&TelnetEvent::Compression {
            enabled: true,
            option: TelnetOption::Mccp3
        }));
        assert!(session.outgoing_mccp3_active());

        let events = session.feed(&[255, 252, 87]); // IAC WONT MCCP3
        assert!(events.contains(&TelnetEvent::Compression {
            enabled: false,
            option: TelnetOption::Mccp3
        }));
        assert!(!session.outgoing_mccp3_active());
        assert!(!session.remote_enabled().contains(&TelnetOption::Mccp3));
    }

    #[test]
    fn mccp_error_is_reported_and_disables_compression() {
        let mut session = TelnetSession::new(SessionConfig::default());
        let events = session.feed(&[
            255, 250, 86, 255, 240, // start MCCP2
            b'n', b'o', b't', b' ', b'z', b'l', b'i', b'b',
        ]);
        assert!(
            events.iter().any(
                |event| matches!(event, TelnetEvent::Error(message) if message.contains("MCCP"))
            )
        );
        assert!(sent_bytes(&events).ends_with(&[255, 254, 86])); // IAC DONT MCCP2
        assert!(!session.compression_active());
    }
}
