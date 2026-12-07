use halbarad_telnet::TelnetOption;
use halbarad_telnet::extensions::{gmcp, msdp, mssp};

use crate::component_traits::MudEngine;
use crate::events::ConnectionEvent;
use crate::shell::ShellAction;

/// Stateful connection/session engine.
///
/// This owns transport-independent session policy: readiness, Telnet echo mode,
/// password-prompt detection, and extension status. Game semantics belong in a
/// later engine layer; this is the policy seam that replaces the echo demo.
#[derive(Debug, Default)]
pub struct SessionEngine {
    ready: bool,
    echo: Option<EchoMode>,
    gmcp_package: Option<String>,
    msdp: Option<msdp::Msdp>,
    mssp: Option<mssp::Mssp>,
    last_option: Option<TelnetOption>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EchoMode {
    pub enabled: bool,
    pub sga: bool,
}

impl SessionEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn echo(&self) -> Option<EchoMode> {
        self.echo
    }

    pub fn gmcp_package(&self) -> Option<&str> {
        self.gmcp_package.as_deref()
    }

    pub fn msdp(&self) -> Option<&msdp::Msdp> {
        self.msdp.as_ref()
    }

    pub fn mssp(&self) -> Option<&mssp::Mssp> {
        self.mssp.as_ref()
    }

    pub fn last_option(&self) -> Option<TelnetOption> {
        self.last_option
    }
}

impl MudEngine for SessionEngine {
    type Event = ConnectionEvent;
    type Action = ShellAction;

    fn apply(&mut self, event: Self::Event) -> Vec<Self::Action> {
        match event {
            ConnectionEvent::Line(line) => {
                self.ready = false;
                let mut actions = vec![ShellAction::ClearPrompt, ShellAction::Print(line.clone())];
                if is_secret_prompt(&line) {
                    actions.push(ShellAction::Secret(true));
                }
                actions
            }
            ConnectionEvent::Prompt(prompt) => {
                let mut actions = vec![ShellAction::Prompt(prompt.clone())];
                if is_secret_prompt(&prompt) {
                    actions.push(ShellAction::Secret(true));
                }
                actions
            }
            ConnectionEvent::Ready => {
                self.ready = true;
                vec![ShellAction::Status("server ready for input".to_owned())]
            }
            ConnectionEvent::Echo { enabled, sga } => {
                self.echo = Some(EchoMode { enabled, sga });
                let mut actions = Vec::new();
                if enabled && !sga {
                    actions.push(ShellAction::Status(
                        "server controls echo: masked input".to_owned(),
                    ));
                    actions.push(ShellAction::Secret(true));
                } else {
                    actions.push(ShellAction::Status(if enabled {
                        "server controls echo (character mode)".to_owned()
                    } else {
                        "echo returned to client".to_owned()
                    }));
                    actions.push(ShellAction::Secret(false));
                }
                actions
            }
            ConnectionEvent::Subnegotiation { option, payload } => {
                self.last_option = Some(option);
                if option == TelnetOption::Gmcp
                    && let Some(message) = gmcp::parse(&payload)
                {
                    self.gmcp_package = Some(message.package.to_owned());
                    return vec![ShellAction::Status(format!("gmcp: {}", message.package))];
                }
                if option == TelnetOption::Msdp {
                    if let Some(message) = msdp::parse(&payload) {
                        let count = message.variables.len();
                        self.msdp = Some(message);
                        return vec![ShellAction::Status(format!("msdp: {count} variables"))];
                    }
                    return vec![ShellAction::Status("msdp: malformed".to_owned())];
                }
                if option == TelnetOption::Mssp {
                    if let Some(message) = mssp::parse(&payload) {
                        let count = message.variables.len();
                        self.mssp = Some(message);
                        return vec![ShellAction::Status(format!("mssp: {count} variables"))];
                    }
                    return vec![ShellAction::Status("mssp: malformed".to_owned())];
                }
                vec![ShellAction::Status(format!(
                    "telnet {}: {} bytes",
                    option.name(),
                    payload.len()
                ))]
            }
            ConnectionEvent::Status(status) => vec![ShellAction::Status(status)],
        }
    }
}

fn is_secret_prompt(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let trimmed = lower.trim_end();
    let mentions_secret =
        lower.contains("password") || lower.contains("passphrase") || lower.contains("passwd");
    let prompt_shaped = trimmed.ends_with(':') || trimmed.ends_with('>');
    mentions_secret && prompt_shaped && trimmed.chars().count() <= 120
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_ready_and_prompts() {
        let mut engine = SessionEngine::new();
        assert!(!engine.is_ready());
        assert_eq!(
            engine.apply(ConnectionEvent::Ready),
            [ShellAction::Status("server ready for input".to_owned())]
        );
        assert!(engine.is_ready());
        assert_eq!(
            engine.apply(ConnectionEvent::Line("hello".to_owned())),
            [
                ShellAction::ClearPrompt,
                ShellAction::Print("hello".to_owned())
            ]
        );
        assert!(!engine.is_ready());
    }

    #[test]
    fn identifies_password_prompts_narrowly() {
        assert!(is_secret_prompt("Password:"));
        assert!(is_secret_prompt("Enter your passphrase: "));
        assert!(is_secret_prompt("passwd> "));
        assert!(!is_secret_prompt("Password: Login accepted"));
        assert!(!is_secret_prompt("your password has expired"));
    }

    #[test]
    fn tracks_echo_and_sga() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply(ConnectionEvent::Echo {
                enabled: true,
                sga: false,
            }),
            [
                ShellAction::Status("server controls echo: masked input".to_owned()),
                ShellAction::Secret(true)
            ]
        );
        assert_eq!(
            engine.echo(),
            Some(EchoMode {
                enabled: true,
                sga: false
            })
        );
        assert_eq!(
            engine.apply(ConnectionEvent::Echo {
                enabled: false,
                sga: false,
            }),
            [
                ShellAction::Status("echo returned to client".to_owned()),
                ShellAction::Secret(false)
            ]
        );
    }

    #[test]
    fn tracks_gmcp_package() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: b"Char.Vitals {\"hp\":100}".to_vec(),
            }),
            [ShellAction::Status("gmcp: Char.Vitals".to_owned())]
        );
        assert_eq!(engine.gmcp_package(), Some("Char.Vitals"));
        assert_eq!(engine.last_option(), Some(TelnetOption::Gmcp));
    }

    #[test]
    fn forwards_transport_status() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply(ConnectionEvent::Status(
                "MCCP2 compression enabled".to_owned()
            )),
            [ShellAction::Status("MCCP2 compression enabled".to_owned())]
        );
    }

    #[test]
    fn decodes_mssp_and_msdp_into_state() {
        let mut engine = SessionEngine::new();
        let mssp_payload = [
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
        assert_eq!(
            engine.apply(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Mssp,
                payload: mssp_payload.to_vec(),
            }),
            [ShellAction::Status("mssp: 1 variables".to_owned())]
        );
        assert_eq!(
            engine.mssp().and_then(|mssp| mssp.get("NAME")),
            Some(["Hal".to_owned()].as_slice())
        );

        let msdp_payload = [
            msdp::VAR,
            b'H',
            b'E',
            b'A',
            b'L',
            b'T',
            b'H',
            msdp::VAL,
            b'1',
            b'0',
            b'0',
        ];
        assert_eq!(
            engine.apply(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Msdp,
                payload: msdp_payload.to_vec(),
            }),
            [ShellAction::Status("msdp: 1 variables".to_owned())]
        );
        assert_eq!(
            engine.msdp().and_then(|msdp| msdp.get("HEALTH")),
            Some(&msdp::MsdpValue::Scalar("100".to_owned()))
        );
    }
}
