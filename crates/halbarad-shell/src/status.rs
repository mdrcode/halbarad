use halbarad_connection::StatusEvent;

pub(super) fn format_status(event: StatusEvent) -> String {
    match event {
        StatusEvent::ServerClosing => "server closing connection".to_owned(),
        StatusEvent::EchoMasked => "server controls echo: masked input".to_owned(),
        StatusEvent::EchoCharacter => "server controls echo (character mode)".to_owned(),
        StatusEvent::EchoClient => "echo returned to client".to_owned(),
        StatusEvent::Gmcp(module) => format!("gmcp: {module}"),
        StatusEvent::Msdp { variables } => format!("msdp: {variables} variables"),
        StatusEvent::MsdpMalformed => "msdp: malformed".to_owned(),
        StatusEvent::Mssp { variables } => format!("mssp: {variables} variables"),
        StatusEvent::MsspMalformed => "mssp: malformed".to_owned(),
        StatusEvent::Telnet { option, bytes } => format!("telnet {option}: {bytes} bytes"),
        StatusEvent::Charset(encoding) => format!("charset: {encoding}"),
        StatusEvent::Compression { enabled, option } => format!(
            "{option} compression {}",
            if enabled { "enabled" } else { "disabled" }
        ),
        StatusEvent::PasswordInput => "password input (masked)".to_owned(),
        StatusEvent::ProtocolError(message) => format!("telnet error: {message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_protocol_and_transport_statuses() {
        assert_eq!(
            format_status(StatusEvent::Gmcp("Char.Vitals".to_owned())),
            "gmcp: Char.Vitals"
        );
        assert_eq!(
            format_status(StatusEvent::Charset("ISO-8859-1".to_owned())),
            "charset: ISO-8859-1"
        );
        assert_eq!(
            format_status(StatusEvent::Telnet {
                option: "GMCP".to_owned(),
                bytes: 12
            }),
            "telnet GMCP: 12 bytes"
        );
        assert_eq!(
            format_status(StatusEvent::Compression {
                enabled: true,
                option: "MCCP2".to_owned(),
            }),
            "MCCP2 compression enabled"
        );
        assert_eq!(
            format_status(StatusEvent::ProtocolError("bad stream".to_owned())),
            "telnet error: bad stream"
        );
    }
}
