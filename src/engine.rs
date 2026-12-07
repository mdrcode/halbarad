use std::fmt::Write as _;

use halbarad_telnet::TelnetOption;
use halbarad_telnet::extensions::{gmcp, msdp, mssp};

use crate::component_traits::MudEngine;
use crate::events::{ConnectionEvent, EngineEvent, PromptEchoPolicy};
use crate::shell::ShellAction;

const MAX_BULK_LINES: usize = 100_000;

/// Stateful connection/session engine.
///
/// This owns transport-independent session policy: readiness, Telnet echo mode,
/// password-prompt detection, and extension status. Game semantics belong in a
/// later engine layer; this is the policy seam that replaces the echo demo.
#[derive(Debug, Default)]
pub struct SessionEngine {
    ready: bool,
    echo: Option<EchoMode>,
    secret: bool,
    secret_from_prompt: bool,
    character_mode: bool,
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
    type Event = EngineEvent;
    type Action = ShellAction;

    fn apply(&mut self, event: Self::Event) -> Vec<Self::Action> {
        match event {
            EngineEvent::Connection(event) => self.apply_connection(event),
            EngineEvent::Input(line) => self.apply_input(&line),
            EngineEvent::SecretInput => {
                self.secret = false;
                self.secret_from_prompt = false;
                vec![ShellAction::SubmitSecret]
            }
        }
    }
}

impl SessionEngine {
    fn apply_connection(&mut self, event: ConnectionEvent) -> Vec<ShellAction> {
        match event {
            ConnectionEvent::Line(line) => {
                self.ready = false;
                let mut actions = vec![ShellAction::ClearPrompt, ShellAction::Print(line.clone())];
                if is_secret_prompt(&line) && !self.secret {
                    self.secret = true;
                    self.secret_from_prompt = true;
                    actions.push(ShellAction::Secret(true));
                }
                actions
            }
            ConnectionEvent::PromptLine(line) => {
                self.ready = false;
                let mut actions = vec![
                    ShellAction::ClearPrompt,
                    ShellAction::PromptLine(line.clone()),
                ];
                if is_secret_prompt(&line.text) && !self.secret {
                    self.secret = true;
                    self.secret_from_prompt = true;
                    actions.push(ShellAction::Secret(true));
                }
                actions
            }
            ConnectionEvent::Prompt(prompt) => {
                let mut actions = vec![ShellAction::Prompt(prompt.clone())];
                if is_secret_prompt(&prompt.text) {
                    if !self.secret {
                        self.secret = true;
                        self.secret_from_prompt = true;
                        actions.push(ShellAction::Secret(true));
                    }
                    if self.character_mode {
                        self.character_mode = false;
                        actions.push(ShellAction::CharacterMode(false));
                    }
                } else if self.secret {
                    self.secret = false;
                    self.secret_from_prompt = false;
                    actions.push(ShellAction::Secret(false));
                }
                actions
            }
            ConnectionEvent::Ready => {
                self.ready = true;
                vec![ShellAction::Status("server ready for input".to_owned())]
            }
            ConnectionEvent::Echo { enabled, sga } => {
                self.echo = Some(EchoMode { enabled, sga });
                if enabled && !sga {
                    self.secret = true;
                    self.secret_from_prompt = false;
                    self.character_mode = false;
                    vec![
                        ShellAction::Secret(true),
                        ShellAction::CharacterMode(false),
                        ShellAction::Status("server controls echo: masked input".to_owned()),
                    ]
                } else if enabled {
                    if self.secret && self.secret_from_prompt {
                        self.character_mode = false;
                        vec![
                            ShellAction::Secret(true),
                            ShellAction::CharacterMode(false),
                            ShellAction::Status("server controls echo: masked input".to_owned()),
                        ]
                    } else {
                        self.secret = false;
                        self.secret_from_prompt = false;
                        self.character_mode = true;
                        vec![
                            ShellAction::Secret(false),
                            ShellAction::CharacterMode(true),
                            ShellAction::Status("server controls echo (character mode)".to_owned()),
                        ]
                    }
                } else {
                    self.secret = false;
                    self.secret_from_prompt = false;
                    self.character_mode = false;
                    vec![
                        ShellAction::Secret(false),
                        ShellAction::CharacterMode(false),
                        ShellAction::Status("echo returned to client".to_owned()),
                    ]
                }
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
            ConnectionEvent::Charset(encoding) => {
                vec![ShellAction::Status(format!("charset: {encoding}"))]
            }
        }
    }

    fn apply_input(&mut self, line: &str) -> Vec<ShellAction> {
        if line == "/prompt-echo" {
            return vec![ShellAction::Status(
                "usage: /prompt-echo inline|separate|off".to_owned(),
            )];
        }
        if let Some(value) = line.strip_prefix("/prompt-echo ") {
            return match PromptEchoPolicy::parse(value.trim()) {
                Some(policy) => vec![
                    ShellAction::SetPromptEcho(policy),
                    ShellAction::Status(format!("prompt echo: {policy}")),
                ],
                None => vec![ShellAction::Status(
                    "usage: /prompt-echo inline|separate|off".to_owned(),
                )],
            };
        }
        if line == "/password" {
            let mut actions = vec![ShellAction::ClearPrompt];
            if !self.secret {
                self.secret = true;
                self.secret_from_prompt = true;
                actions.push(ShellAction::Secret(true));
            }
            actions.push(ShellAction::Status("password input (masked)".to_owned()));
            return actions;
        }
        if line == "/quit" {
            return vec![ShellAction::Quit];
        }
        if line == "/stream" {
            let mut actions = [
                "Hello ",
                "from ",
                "the in-memory connection.\n",
                "Partial tail stays live.",
            ]
            .into_iter()
            .map(|chunk| ShellAction::StreamChunk(chunk.to_owned()))
            .collect::<Vec<_>>();
            actions.push(ShellAction::Status(
                "demo stream: partial tail live".to_owned(),
            ));
            return actions;
        }
        if let Some(rest) = line.strip_prefix("/stream ") {
            return match rest.trim().parse::<usize>() {
                Ok(count) if count > 0 => {
                    let requested = count;
                    let count = count.min(MAX_BULK_LINES);
                    vec![
                        ShellAction::StreamChunk(bulk_text(count)),
                        ShellAction::Status(format!(
                            "bulk stream: {count} lines{}",
                            if requested > count { " (capped)" } else { "" }
                        )),
                    ]
                }
                _ => vec![ShellAction::Status("usage: /stream [count]".to_owned())],
            };
        }
        vec![ShellAction::SubmitInput(line.to_owned())]
    }
}

fn bulk_text(count: usize) -> String {
    let mut text = String::with_capacity(count * 32);
    for index in 0..count {
        let _ = writeln!(text, "stream {index:05} | bulk scroll test");
    }
    text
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
    use crate::events::Prompt;
    use halbarad_telnet::CharacterEncoding;

    fn prompt(text: &str) -> Prompt {
        Prompt {
            text: text.to_owned(),
            generation: 1,
        }
    }

    #[test]
    fn password_prompt_is_idempotent_until_a_normal_prompt() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Prompt(prompt("Account password:"))),
            [
                ShellAction::Prompt(prompt("Account password:")),
                ShellAction::Secret(true)
            ]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Prompt(prompt("Account password:"))),
            [ShellAction::Prompt(prompt("Account password:"))]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Prompt(prompt("Account>"))),
            [
                ShellAction::Prompt(prompt("Account>")),
                ShellAction::Secret(false)
            ]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Prompt(prompt("Account>"))),
            [ShellAction::Prompt(prompt("Account>"))]
        );
    }

    #[test]
    fn secret_submission_leaves_secret_mode() {
        let mut engine = SessionEngine::new();
        engine.apply_connection(ConnectionEvent::Prompt(prompt("Password:")));
        assert_eq!(
            engine.apply(EngineEvent::SecretInput),
            [ShellAction::SubmitSecret]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Prompt(prompt("Password:"))),
            [
                ShellAction::Prompt(prompt("Password:")),
                ShellAction::Secret(true)
            ]
        );
    }

    #[test]
    fn secret_prompt_wins_over_echo_character_mode() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Prompt(prompt("Account password:"))),
            [
                ShellAction::Prompt(prompt("Account password:")),
                ShellAction::Secret(true)
            ]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Echo {
                enabled: true,
                sga: true,
            }),
            [
                ShellAction::Secret(true),
                ShellAction::CharacterMode(false),
                ShellAction::Status("server controls echo: masked input".to_owned())
            ]
        );

        let mut engine = SessionEngine::new();
        engine.apply_connection(ConnectionEvent::Echo {
            enabled: true,
            sga: true,
        });
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Prompt(prompt("Account password:"))),
            [
                ShellAction::Prompt(prompt("Account password:")),
                ShellAction::Secret(true),
                ShellAction::CharacterMode(false)
            ]
        );
    }

    #[test]
    fn tracks_ready_and_prompts() {
        let mut engine = SessionEngine::new();
        assert!(!engine.is_ready());
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Ready),
            [ShellAction::Status("server ready for input".to_owned())]
        );
        assert!(engine.is_ready());
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Line("hello".to_owned())),
            [
                ShellAction::ClearPrompt,
                ShellAction::Print("hello".to_owned())
            ]
        );
        assert!(!engine.is_ready());
    }

    #[test]
    fn routes_prompt_echo_policy() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply(EngineEvent::Input("/prompt-echo separate".to_owned())),
            [
                ShellAction::SetPromptEcho(PromptEchoPolicy::Separate),
                ShellAction::Status("prompt echo: separate".to_owned())
            ]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/prompt-echo nope".to_owned())),
            [ShellAction::Status(
                "usage: /prompt-echo inline|separate|off".to_owned()
            )]
        );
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
            engine.apply_connection(ConnectionEvent::Echo {
                enabled: true,
                sga: false,
            }),
            [
                ShellAction::Secret(true),
                ShellAction::CharacterMode(false),
                ShellAction::Status("server controls echo: masked input".to_owned())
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
            engine.apply_connection(ConnectionEvent::Echo {
                enabled: false,
                sga: false,
            }),
            [
                ShellAction::Secret(false),
                ShellAction::CharacterMode(false),
                ShellAction::Status("echo returned to client".to_owned())
            ]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Echo {
                enabled: true,
                sga: true,
            }),
            [
                ShellAction::Secret(false),
                ShellAction::CharacterMode(true),
                ShellAction::Status("server controls echo (character mode)".to_owned())
            ]
        );
    }

    #[test]
    fn tracks_gmcp_package() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: b"Char.Vitals {\"hp\":100}".to_vec(),
            }),
            [ShellAction::Status("gmcp: Char.Vitals".to_owned())]
        );
        assert_eq!(engine.gmcp_package(), Some("Char.Vitals"));
        assert_eq!(engine.last_option(), Some(TelnetOption::Gmcp));
    }

    #[test]
    fn reports_negotiated_charset() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Charset(CharacterEncoding::Latin1)),
            [ShellAction::Status("charset: ISO-8859-1".to_owned())]
        );
    }

    #[test]
    fn forwards_transport_status() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Status(
                "MCCP2 compression enabled".to_owned()
            )),
            [ShellAction::Status("MCCP2 compression enabled".to_owned())]
        );
    }

    #[test]
    fn routes_input_commands_and_submissions() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply(EngineEvent::Input("/password".to_owned())),
            [
                ShellAction::ClearPrompt,
                ShellAction::Secret(true),
                ShellAction::Status("password input (masked)".to_owned())
            ]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/quit".to_owned())),
            [ShellAction::Quit]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("hello".to_owned())),
            [ShellAction::SubmitInput("hello".to_owned())]
        );
        assert_eq!(
            engine.apply(EngineEvent::SecretInput),
            [ShellAction::SubmitSecret]
        );
    }

    #[test]
    fn stream_commands_emit_chunks() {
        let mut engine = SessionEngine::new();
        let actions = engine.apply(EngineEvent::Input("/stream 3".to_owned()));
        assert!(matches!(
            &actions[0],
            ShellAction::StreamChunk(chunk)
                if chunk.lines().count() == 3
                    && chunk.starts_with("stream 00000 | bulk scroll test\n")
        ));
        assert_eq!(
            actions[1],
            ShellAction::Status("bulk stream: 3 lines".to_owned())
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/stream nope".to_owned())),
            [ShellAction::Status("usage: /stream [count]".to_owned())]
        );
    }

    #[test]
    fn bulk_text_generates_requested_lines() {
        let text = bulk_text(500);
        assert_eq!(text.lines().count(), 500);
        assert!(text.starts_with("stream 00000 | bulk scroll test\n"));
        assert!(text.ends_with("stream 00499 | bulk scroll test\n"));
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
            engine.apply_connection(ConnectionEvent::Subnegotiation {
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
            engine.apply_connection(ConnectionEvent::Subnegotiation {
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
