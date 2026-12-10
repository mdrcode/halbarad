use std::fmt;

pub const IAC: u8 = 255;
pub const DONT: u8 = 254;
pub const DO: u8 = 253;
pub const WONT: u8 = 252;
pub const WILL: u8 = 251;
pub const SB: u8 = 250;
pub const GA: u8 = 249;
pub const EL: u8 = 248;
pub const EC: u8 = 247;
pub const AYT: u8 = 246;
pub const AO: u8 = 245;
pub const IP: u8 = 244;
pub const BRK: u8 = 243;
pub const DM: u8 = 242;
pub const NOP: u8 = 241;
pub const SE: u8 = 240;
pub const EOR: u8 = 239;
pub const ABORT: u8 = 238;
pub const SUSP: u8 = 237;
pub const EOF: u8 = 236;

/// Telnet command bytes that are not option negotiation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TelnetCommand {
    EndOfFile,
    Suspend,
    Abort,
    EndOfRecord,
    NoOperation,
    DataMark,
    Break,
    InterruptProcess,
    AbortOutput,
    AreYouThere,
    EraseCharacter,
    EraseLine,
    GoAhead,
}

impl TelnetCommand {
    pub fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            EOF => Self::EndOfFile,
            SUSP => Self::Suspend,
            ABORT => Self::Abort,
            EOR => Self::EndOfRecord,
            NOP => Self::NoOperation,
            DM => Self::DataMark,
            BRK => Self::Break,
            IP => Self::InterruptProcess,
            AO => Self::AbortOutput,
            AYT => Self::AreYouThere,
            EC => Self::EraseCharacter,
            EL => Self::EraseLine,
            GA => Self::GoAhead,
            _ => return None,
        })
    }

    pub fn byte(self) -> u8 {
        match self {
            Self::EndOfFile => EOF,
            Self::Suspend => SUSP,
            Self::Abort => ABORT,
            Self::EndOfRecord => EOR,
            Self::NoOperation => NOP,
            Self::DataMark => DM,
            Self::Break => BRK,
            Self::InterruptProcess => IP,
            Self::AbortOutput => AO,
            Self::AreYouThere => AYT,
            Self::EraseCharacter => EC,
            Self::EraseLine => EL,
            Self::GoAhead => GA,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::EndOfFile => "EOF",
            Self::Suspend => "SUSP",
            Self::Abort => "ABORT",
            Self::EndOfRecord => "EOR",
            Self::NoOperation => "NOP",
            Self::DataMark => "DM",
            Self::Break => "BRK",
            Self::InterruptProcess => "IP",
            Self::AbortOutput => "AO",
            Self::AreYouThere => "AYT",
            Self::EraseCharacter => "EC",
            Self::EraseLine => "EL",
            Self::GoAhead => "GA",
        }
    }
}

/// The four Telnet option-negotiation verbs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Negotiation {
    Will,
    Wont,
    Do,
    Dont,
}

impl Negotiation {
    pub fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            WILL => Self::Will,
            WONT => Self::Wont,
            DO => Self::Do,
            DONT => Self::Dont,
            _ => return None,
        })
    }

    pub fn byte(self) -> u8 {
        match self {
            Self::Will => WILL,
            Self::Wont => WONT,
            Self::Do => DO,
            Self::Dont => DONT,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Will => "WILL",
            Self::Wont => "WONT",
            Self::Do => "DO",
            Self::Dont => "DONT",
        }
    }
}

/// Common Telnet/MUD options. Unknown options are preserved as `Other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TelnetOption {
    Binary,
    Echo,
    SuppressGoAhead,
    Status,
    TimingMark,
    TerminalType,
    EndOfRecord,
    Naws,
    Linemode,
    Environment,
    Charset,
    Msdp,
    Mssp,
    Mccp2,
    Mccp3,
    Msp,
    Mxp,
    Zmp,
    Gmcp,
    Other(u8),
}

impl TelnetOption {
    pub fn from_byte(byte: u8) -> Self {
        match byte {
            0 => Self::Binary,
            1 => Self::Echo,
            3 => Self::SuppressGoAhead,
            5 => Self::Status,
            6 => Self::TimingMark,
            24 => Self::TerminalType,
            25 => Self::EndOfRecord,
            31 => Self::Naws,
            34 => Self::Linemode,
            36 => Self::Environment,
            42 => Self::Charset,
            69 => Self::Msdp,
            70 => Self::Mssp,
            86 => Self::Mccp2,
            87 => Self::Mccp3,
            90 => Self::Msp,
            91 => Self::Mxp,
            93 => Self::Zmp,
            201 => Self::Gmcp,
            other => Self::Other(other),
        }
    }

    pub fn byte(self) -> u8 {
        match self {
            Self::Binary => 0,
            Self::Echo => 1,
            Self::SuppressGoAhead => 3,
            Self::Status => 5,
            Self::TimingMark => 6,
            Self::TerminalType => 24,
            Self::EndOfRecord => 25,
            Self::Naws => 31,
            Self::Linemode => 34,
            Self::Environment => 36,
            Self::Charset => 42,
            Self::Msdp => 69,
            Self::Mssp => 70,
            Self::Mccp2 => 86,
            Self::Mccp3 => 87,
            Self::Msp => 90,
            Self::Mxp => 91,
            Self::Zmp => 93,
            Self::Gmcp => 201,
            Self::Other(byte) => byte,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Binary => "BINARY",
            Self::Echo => "ECHO",
            Self::SuppressGoAhead => "SGA",
            Self::Status => "STATUS",
            Self::TimingMark => "TIMING-MARK",
            Self::TerminalType => "TTYPE",
            Self::EndOfRecord => "EOR",
            Self::Naws => "NAWS",
            Self::Linemode => "LINEMODE",
            Self::Environment => "ENVIRON",
            Self::Charset => "CHARSET",
            Self::Msdp => "MSDP",
            Self::Mssp => "MSSP",
            Self::Mccp2 => "MCCP2",
            Self::Mccp3 => "MCCP3",
            Self::Msp => "MSP",
            Self::Mxp => "MXP",
            Self::Zmp => "ZMP",
            Self::Gmcp => "GMCP",
            Self::Other(_) => "UNKNOWN",
        }
    }

    pub fn is_known(self) -> bool {
        !matches!(self, Self::Other(_))
    }
}

impl fmt::Display for TelnetOption {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Other(byte) => write!(formatter, "OPTION({byte})"),
            other => formatter.write_str(other.name()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_options_round_trip() {
        for option in [
            TelnetOption::Naws,
            TelnetOption::TerminalType,
            TelnetOption::Gmcp,
            TelnetOption::Mssp,
            TelnetOption::Other(200),
        ] {
            assert_eq!(TelnetOption::from_byte(option.byte()), option);
        }
    }

    #[test]
    fn commands_round_trip() {
        for command in [
            TelnetCommand::NoOperation,
            TelnetCommand::GoAhead,
            TelnetCommand::EndOfRecord,
        ] {
            assert_eq!(TelnetCommand::from_byte(command.byte()), Some(command));
        }
    }
}
