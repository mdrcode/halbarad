use super::encoding::CharacterEncoding;
use super::protocol::{
    DO, DONT, IAC, Negotiation, SB, SE, TelnetCommand, TelnetOption, WILL, WONT,
};

/// A semantic outbound frame. The encoded bytes travel alongside it so the
/// connection can write without re-decoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutboundFrame {
    Negotiation {
        command: Negotiation,
        option: TelnetOption,
    },
    Subnegotiation {
        option: TelnetOption,
        payload: Vec<u8>,
    },
    Command(TelnetCommand),
}

/// Events emitted by the Telnet codec or negotiation session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TelnetEvent {
    /// Application data after Telnet escaping/command removal.
    Data(Vec<u8>),
    /// A non-negotiation Telnet command.
    Command(TelnetCommand),
    /// A WILL/WONT/DO/DONT negotiation event.
    Negotiation {
        command: Negotiation,
        option: TelnetOption,
    },
    /// A subnegotiation payload for an option.
    Subnegotiation {
        option: TelnetOption,
        payload: Vec<u8>,
    },
    /// Server-controlled echo state changed.
    EchoMode { enabled: bool, sga: bool },
    /// CHARSET negotiation selected a text encoding.
    Charset { encoding: CharacterEncoding },
    /// MCCP compression started or stopped.
    Compression { enabled: bool, option: TelnetOption },
    /// GMCP negotiation completed and the client handshake was sent.
    GmcpReady { advertised_specs: Vec<String> },
    /// GMCP was disabled by the peer.
    GmcpDisabled,
    /// Protocol-level error surfaced by a session layer.
    Error(String),
    /// Bytes the session wants written back to the peer, plus their semantic
    /// frames when known.
    Send {
        frames: Vec<OutboundFrame>,
        bytes: Vec<u8>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Data,
    Iac,
    Negotiation(Negotiation),
    SubnegotiationOption,
    Subnegotiation,
    SubnegotiationIac,
}

/// Incremental Telnet byte-stream codec.
///
/// The codec accepts arbitrary fragmentation, strips protocol commands from
/// application data, and preserves literal `IAC` bytes through `IAC IAC`
/// escaping.
#[derive(Debug, Default)]
pub struct TelnetCodec {
    state: State,
    option: Option<TelnetOption>,
    subnegotiation: Vec<u8>,
    data: Vec<u8>,
}

impl TelnetCodec {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, bytes: &[u8], events: &mut Vec<TelnetEvent>) {
        for &byte in bytes {
            self.feed_one(byte, events);
        }
        self.flush(events);
    }

    pub(crate) fn feed_one(&mut self, byte: u8, events: &mut Vec<TelnetEvent>) {
        match self.state {
            State::Data => {
                if byte == IAC {
                    self.state = State::Iac;
                } else {
                    self.data.push(byte);
                }
            }
            State::Iac => match byte {
                IAC => {
                    self.data.push(IAC);
                    self.state = State::Data;
                }
                WILL | WONT | DO | DONT => {
                    if let Some(command) = Negotiation::from_byte(byte) {
                        self.flush_data(events);
                        self.state = State::Negotiation(command);
                    }
                }
                SB => {
                    self.flush_data(events);
                    self.state = State::SubnegotiationOption;
                }
                _ => {
                    if let Some(command) = TelnetCommand::from_byte(byte) {
                        self.flush_data(events);
                        events.push(TelnetEvent::Command(command));
                    }
                    self.state = State::Data;
                }
            },
            State::Negotiation(command) => {
                self.flush_data(events);
                events.push(TelnetEvent::Negotiation {
                    command,
                    option: TelnetOption::from_byte(byte),
                });
                self.state = State::Data;
            }
            State::SubnegotiationOption => {
                self.option = Some(TelnetOption::from_byte(byte));
                self.subnegotiation.clear();
                self.state = State::Subnegotiation;
            }
            State::Subnegotiation => {
                if byte == IAC {
                    self.state = State::SubnegotiationIac;
                } else {
                    self.subnegotiation.push(byte);
                }
            }
            State::SubnegotiationIac => {
                if byte == SE {
                    events.push(TelnetEvent::Subnegotiation {
                        option: self.option.unwrap_or(TelnetOption::Other(0)),
                        payload: std::mem::take(&mut self.subnegotiation),
                    });
                    self.option = None;
                    self.state = State::Data;
                } else if byte == IAC {
                    self.subnegotiation.push(IAC);
                    self.state = State::Subnegotiation;
                } else {
                    self.state = State::Subnegotiation;
                }
            }
        }
    }

    pub(crate) fn flush(&mut self, events: &mut Vec<TelnetEvent>) {
        self.flush_data(events);
    }

    fn flush_data(&mut self, events: &mut Vec<TelnetEvent>) {
        if !self.data.is_empty() {
            events.push(TelnetEvent::Data(std::mem::take(&mut self.data)));
        }
    }
}

/// Encode application bytes, escaping literal IAC.
pub fn encode_data(input: &[u8], out: &mut Vec<u8>) {
    for &byte in input {
        out.push(byte);
        if byte == IAC {
            out.push(IAC);
        }
    }
}

pub fn encode_command(command: TelnetCommand, out: &mut Vec<u8>) {
    out.extend_from_slice(&[IAC, command.byte()]);
}

pub fn encode_negotiation(command: Negotiation, option: TelnetOption, out: &mut Vec<u8>) {
    out.extend_from_slice(&[IAC, command.byte(), option.byte()]);
}

pub fn encode_subnegotiation(option: TelnetOption, payload: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&[IAC, SB, option.byte()]);
    encode_data(payload, out);
    out.extend_from_slice(&[IAC, SE]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{DONT, GA};

    #[test]
    fn unescapes_literal_iac_in_data() {
        let mut codec = TelnetCodec::new();
        let mut events = Vec::new();
        codec.feed(&[b'a', IAC, IAC, b'b'], &mut events);
        assert_eq!(events, [TelnetEvent::Data(vec![b'a', IAC, b'b'])]);
    }

    #[test]
    fn parses_fragmented_negotiation() {
        let mut codec = TelnetCodec::new();
        let mut events = Vec::new();
        codec.feed(&[IAC], &mut events);
        codec.feed(&[WILL, 31], &mut events);
        assert_eq!(
            events,
            [TelnetEvent::Negotiation {
                command: Negotiation::Will,
                option: TelnetOption::Naws,
            }]
        );
    }

    #[test]
    fn parses_subnegotiation_with_escaped_iac() {
        let mut codec = TelnetCodec::new();
        let mut events = Vec::new();
        codec.feed(&[IAC, SB, 24, 0, b'x', IAC, IAC, IAC, SE], &mut events);
        assert_eq!(
            events,
            [TelnetEvent::Subnegotiation {
                option: TelnetOption::TerminalType,
                payload: vec![0, b'x', IAC],
            }]
        );
    }

    #[test]
    fn separates_data_commands_and_negotiation() {
        let mut codec = TelnetCodec::new();
        let mut events = Vec::new();
        codec.feed(&[b'h', b'i', IAC, GA, IAC, DONT, 24, b'!'], &mut events);
        assert_eq!(
            events,
            [
                TelnetEvent::Data(b"hi".to_vec()),
                TelnetEvent::Command(TelnetCommand::GoAhead),
                TelnetEvent::Negotiation {
                    command: Negotiation::Dont,
                    option: TelnetOption::TerminalType,
                },
                TelnetEvent::Data(b"!".to_vec()),
            ]
        );
    }

    #[test]
    fn encoders_round_trip_through_codec() {
        let mut encoded = Vec::new();
        encode_data(&[b'a', IAC, b'b'], &mut encoded);
        encode_negotiation(Negotiation::Do, TelnetOption::Gmcp, &mut encoded);
        encode_subnegotiation(TelnetOption::TerminalType, &[0, b'X'], &mut encoded);

        let mut codec = TelnetCodec::new();
        let mut events = Vec::new();
        codec.feed(&encoded, &mut events);

        assert_eq!(
            events,
            [
                TelnetEvent::Data(vec![b'a', IAC, b'b']),
                TelnetEvent::Negotiation {
                    command: Negotiation::Do,
                    option: TelnetOption::Gmcp,
                },
                TelnetEvent::Subnegotiation {
                    option: TelnetOption::TerminalType,
                    payload: vec![0, b'X'],
                },
            ]
        );
    }
}
