use halbarad_engine::StatusEvent;

pub(super) fn format_status(event: StatusEvent) -> String {
    match event {
        StatusEvent::ServerReady => "server ready for input".to_owned(),
        StatusEvent::WaitingForServer => "waiting for server".to_owned(),
        StatusEvent::ServerClosing => "server closing connection".to_owned(),
        StatusEvent::EchoMasked => "server controls echo: masked input".to_owned(),
        StatusEvent::EchoCharacter => "server controls echo (character mode)".to_owned(),
        StatusEvent::EchoClient => "echo returned to client".to_owned(),
        StatusEvent::Gmcp(package) => format!("gmcp: {package}"),
        StatusEvent::Msdp { variables } => format!("msdp: {variables} variables"),
        StatusEvent::MsdpMalformed => "msdp: malformed".to_owned(),
        StatusEvent::Mssp { variables } => format!("mssp: {variables} variables"),
        StatusEvent::MsspMalformed => "mssp: malformed".to_owned(),
        StatusEvent::Telnet { option, bytes } => {
            format!("telnet {}: {bytes} bytes", option.name())
        }
        StatusEvent::Charset(encoding) => format!("charset: {encoding}"),
        StatusEvent::PromptEcho(policy) => format!("prompt echo: {policy}"),
        StatusEvent::PromptEchoUsage => "usage: /prompt-echo inline|separate|off".to_owned(),
        StatusEvent::PasswordInput => "password input (masked)".to_owned(),
        StatusEvent::Transport(text) | StatusEvent::Text(text) => text,
    }
}

#[cfg(test)]
mod tests {
    use halbarad_connection::telnet::{CharacterEncoding, TelnetOption};

    use super::*;

    #[test]
    fn formats_protocol_and_transport_statuses() {
        assert_eq!(
            format_status(StatusEvent::ServerReady),
            "server ready for input"
        );
        assert_eq!(
            format_status(StatusEvent::Gmcp("Char.Vitals".to_owned())),
            "gmcp: Char.Vitals"
        );
        assert_eq!(
            format_status(StatusEvent::Charset(CharacterEncoding::Latin1)),
            "charset: ISO-8859-1"
        );
        assert_eq!(
            format_status(StatusEvent::Telnet {
                option: TelnetOption::Gmcp,
                bytes: 12
            }),
            "telnet GMCP: 12 bytes"
        );
        assert_eq!(
            format_status(StatusEvent::Transport("MCCP2 enabled".to_owned())),
            "MCCP2 enabled"
        );
    }
}
