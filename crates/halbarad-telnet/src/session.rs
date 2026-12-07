use std::collections::BTreeSet;

use crate::TelnetCodec;
use crate::codec::{TelnetEvent, encode_data, encode_negotiation, encode_subnegotiation};
use crate::extensions::naws::Naws;
use crate::extensions::ttype;
use crate::protocol::{Negotiation, TelnetOption};

/// Session policy for initial option offers and terminal metadata.
#[derive(Clone, Debug)]
pub struct SessionConfig {
    pub terminal_type: String,
    pub window_size: Naws,
    pub offer_local: BTreeSet<TelnetOption>,
    pub offer_remote: BTreeSet<TelnetOption>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            terminal_type: "HALBARAD".to_owned(),
            window_size: Naws::new(80, 24),
            offer_local: [
                TelnetOption::SuppressGoAhead,
                TelnetOption::TerminalType,
                TelnetOption::Naws,
            ]
            .into_iter()
            .collect(),
            offer_remote: [
                TelnetOption::SuppressGoAhead,
                TelnetOption::Gmcp,
                TelnetOption::Msdp,
                TelnetOption::Mssp,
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
        }
    }

    pub fn config(&self) -> &SessionConfig {
        &self.config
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
        let mut raw = Vec::new();
        self.codec.feed(bytes, &mut raw);

        let mut events = Vec::new();
        for event in raw {
            match event {
                TelnetEvent::Negotiation { command, option } => {
                    self.handle_negotiation(command, option, &mut events);
                }
                TelnetEvent::Subnegotiation { option, payload } => {
                    self.handle_subnegotiation(option, &payload, &mut events);
                }
                other => events.push(other),
            }
        }
        events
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
        if option == TelnetOption::Echo {
            self.handle_echo(command, events);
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
                    if newly_enabled && !self.remote_offered.contains(&option) {
                        self.remote_offered.insert(option);
                        send_negotiation(Negotiation::Do, option, events);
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
            }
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
    let mut bytes = Vec::new();
    encode_negotiation(command, option, &mut bytes);
    events.push(TelnetEvent::Send(bytes));
}

fn send_subnegotiation(option: TelnetOption, payload: &[u8], events: &mut Vec<TelnetEvent>) {
    let mut bytes = Vec::new();
    encode_subnegotiation(option, payload, &mut bytes);
    events.push(TelnetEvent::Send(bytes));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extensions::naws::Naws;

    fn sent_bytes(events: &[TelnetEvent]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for event in events {
            if let TelnetEvent::Send(payload) = event {
                bytes.extend_from_slice(payload);
            }
        }
        bytes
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
                command: Negotiation::Do,
                option: TelnetOption::Gmcp
            }
        )));
        assert!(session.start().is_empty());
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
        assert_eq!(
            sent_bytes(&events),
            [255, 253, 201] // IAC DO GMCP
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
}
