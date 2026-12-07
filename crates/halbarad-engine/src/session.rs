use halbarad_connection::ConnectionEvent;
use halbarad_connection::telnet::TelnetOption;
use halbarad_connection::telnet::extensions::{msdp, mssp};
use halbarad_connection::telnet::gmcp;

use crate::MudEngine;
use crate::actions::{ShellAction, StatusEvent};
use crate::events::{EngineEvent, PromptEchoPolicy};
use crate::gmcp::{
    CHAR_NAME, CHAR_STATUS_VARS, CHAR_VITALS, CharName, CharStatusVars, CharVitals,
    parse_char_name, parse_char_status_vars, parse_char_vitals,
};

const KEEPALIVE_INTERVAL_MS: u64 = 60_000;
const PING_INITIAL_DELAY_MS: u64 = 1_000;
const PING_INTERVAL_MS: u64 = 10_000;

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
    gmcp_ready: bool,
    now_ms: u64,
    keepalive_at: Option<u64>,
    ping_at: Option<u64>,
    ping_sent_at: Option<u64>,
    last_ping_ms: Option<u64>,
    char_name: Option<CharName>,
    vitals: Option<CharVitals>,
    status_vars: Option<CharStatusVars>,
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

    pub fn last_ping_ms(&self) -> Option<u64> {
        self.last_ping_ms
    }

    pub fn char_name(&self) -> Option<&CharName> {
        self.char_name.as_ref()
    }

    pub fn vitals(&self) -> Option<&CharVitals> {
        self.vitals.as_ref()
    }

    pub fn status_vars(&self) -> Option<&CharStatusVars> {
        self.status_vars.as_ref()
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
                self.ready = false;
                vec![ShellAction::Readiness(false), ShellAction::SubmitSecret]
            }
            EngineEvent::Tick(now) => self.tick(now),
            EngineEvent::Clock(now) => {
                self.now_ms = now;
                Vec::new()
            }
        }
    }
}

impl SessionEngine {
    fn apply_connection(&mut self, event: ConnectionEvent) -> Vec<ShellAction> {
        match event {
            ConnectionEvent::Line(line) => {
                self.ready = false;
                let mut actions = vec![
                    ShellAction::Readiness(false),
                    ShellAction::ClearPrompt,
                    ShellAction::Print(line.clone()),
                ];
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
                    ShellAction::Readiness(false),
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
                vec![ShellAction::Readiness(true)]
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
                        ShellAction::Status(StatusEvent::EchoMasked),
                    ]
                } else if enabled {
                    if self.secret && self.secret_from_prompt {
                        self.character_mode = false;
                        vec![
                            ShellAction::Secret(true),
                            ShellAction::CharacterMode(false),
                            ShellAction::Status(StatusEvent::EchoMasked),
                        ]
                    } else {
                        self.secret = false;
                        self.secret_from_prompt = false;
                        self.character_mode = true;
                        vec![
                            ShellAction::Secret(false),
                            ShellAction::CharacterMode(true),
                            ShellAction::Status(StatusEvent::EchoCharacter),
                        ]
                    }
                } else {
                    self.secret = false;
                    self.secret_from_prompt = false;
                    self.character_mode = false;
                    vec![
                        ShellAction::Secret(false),
                        ShellAction::CharacterMode(false),
                        ShellAction::Status(StatusEvent::EchoClient),
                    ]
                }
            }
            ConnectionEvent::GmcpReady => {
                self.gmcp_ready = true;
                self.keepalive_at = None;
                self.ping_at = None;
                self.ping_sent_at = None;
                vec![ShellAction::Status(StatusEvent::Gmcp("ready".to_owned()))]
            }
            ConnectionEvent::Subnegotiation { option, payload } => {
                self.last_option = Some(option);
                if option == TelnetOption::Gmcp
                    && let Some(message) = gmcp::parse(&payload)
                {
                    self.gmcp_package = Some(message.package.to_owned());
                    if message.package.eq_ignore_ascii_case(gmcp::core::PING) {
                        let Some(sent_at) = self.ping_sent_at.take() else {
                            return Vec::new();
                        };
                        let rtt = self.now_ms.saturating_sub(sent_at);
                        self.last_ping_ms = Some(rtt);
                        return vec![ShellAction::Status(StatusEvent::Ping(rtt))];
                    }
                    if message.package.eq_ignore_ascii_case(CHAR_NAME)
                        && let Some(name) = parse_char_name(message.json)
                    {
                        self.char_name = Some(name.clone());
                        return vec![ShellAction::CharName(name)];
                    }
                    if message.package.eq_ignore_ascii_case(CHAR_VITALS)
                        && let Some(update) = parse_char_vitals(message.json)
                    {
                        let vitals = self.vitals.get_or_insert_default();
                        vitals.merge(update);
                        return vec![ShellAction::Vitals(vitals.clone())];
                    }
                    if message.package.eq_ignore_ascii_case(CHAR_STATUS_VARS)
                        && let Some(update) = parse_char_status_vars(message.json)
                    {
                        self.status_vars.get_or_insert_default().extend(update);
                        return Vec::new();
                    }
                    if message.package.eq_ignore_ascii_case(gmcp::core::GOODBYE) {
                        let reason = gmcp::core::goodbye_reason(message.json)
                            .unwrap_or_else(|| message.json.trim_matches('"').to_owned());
                        let mut actions = Vec::new();
                        if !reason.is_empty() {
                            actions.push(ShellAction::Print(reason));
                        }
                        actions.push(ShellAction::Status(StatusEvent::ServerClosing));
                        return actions;
                    }
                    return vec![ShellAction::Status(StatusEvent::Gmcp(
                        message.package.to_owned(),
                    ))];
                }
                if option == TelnetOption::Msdp {
                    if let Some(message) = msdp::parse(&payload) {
                        let count = message.variables.len();
                        self.msdp = Some(message);
                        return vec![ShellAction::Status(StatusEvent::Msdp { variables: count })];
                    }
                    return vec![ShellAction::Status(StatusEvent::MsdpMalformed)];
                }
                if option == TelnetOption::Mssp {
                    if let Some(message) = mssp::parse(&payload) {
                        let count = message.variables.len();
                        self.mssp = Some(message);
                        return vec![ShellAction::Status(StatusEvent::Mssp { variables: count })];
                    }
                    return vec![ShellAction::Status(StatusEvent::MsspMalformed)];
                }
                vec![ShellAction::Status(StatusEvent::Telnet {
                    option,
                    bytes: payload.len(),
                })]
            }
            ConnectionEvent::Status(status) => {
                vec![ShellAction::Status(StatusEvent::Transport(status))]
            }
            ConnectionEvent::Charset(encoding) => {
                vec![ShellAction::Status(StatusEvent::Charset(encoding))]
            }
        }
    }

    fn tick(&mut self, now: u64) -> Vec<ShellAction> {
        self.now_ms = now;
        if !self.gmcp_ready {
            return Vec::new();
        }

        let mut actions = Vec::new();
        match self.keepalive_at {
            None => {
                self.keepalive_at = Some(now.saturating_add(KEEPALIVE_INTERVAL_MS));
            }
            Some(at) if now >= at => {
                actions.push(ShellAction::SendGmcp(gmcp::core::keepalive()));
                self.keepalive_at = Some(now.saturating_add(KEEPALIVE_INTERVAL_MS));
            }
            Some(_) => {}
        }
        match self.ping_at {
            None => {
                self.ping_at = Some(now.saturating_add(PING_INITIAL_DELAY_MS));
            }
            Some(at) if now >= at => {
                actions.push(ShellAction::SendGmcp(gmcp::core::ping(self.last_ping_ms)));
                self.ping_sent_at = Some(now);
                self.ping_at = Some(now.saturating_add(PING_INTERVAL_MS));
            }
            Some(_) => {}
        }
        actions
    }

    fn apply_input(&mut self, line: &str) -> Vec<ShellAction> {
        if line == "/prompt-echo" {
            return vec![ShellAction::Status(StatusEvent::PromptEchoUsage)];
        }
        if let Some(value) = line.strip_prefix("/prompt-echo ") {
            return match PromptEchoPolicy::parse(value.trim()) {
                Some(policy) => vec![
                    ShellAction::SetPromptEcho(policy),
                    ShellAction::Status(StatusEvent::PromptEcho(policy)),
                ],
                None => vec![ShellAction::Status(StatusEvent::PromptEchoUsage)],
            };
        }
        if line == "/password" {
            let mut actions = vec![ShellAction::ClearPrompt];
            if !self.secret {
                self.secret = true;
                self.secret_from_prompt = true;
                actions.push(ShellAction::Secret(true));
            }
            actions.push(ShellAction::Status(StatusEvent::PasswordInput));
            return actions;
        }
        if line == "/quit" {
            return vec![ShellAction::Quit];
        }
        self.ready = false;
        vec![
            ShellAction::Readiness(false),
            ShellAction::SubmitInput(line.to_owned()),
        ]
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
    use crate::VitalsValue;
    use halbarad_connection::Prompt;
    use halbarad_connection::telnet::CharacterEncoding;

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
            [ShellAction::Readiness(false), ShellAction::SubmitSecret]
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
                ShellAction::Status(StatusEvent::EchoMasked)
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
            [ShellAction::Readiness(true)]
        );
        assert!(engine.is_ready());
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Line("hello".to_owned())),
            [
                ShellAction::Readiness(false),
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
                ShellAction::Status(StatusEvent::PromptEcho(PromptEchoPolicy::Separate))
            ]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/prompt-echo nope".to_owned())),
            [ShellAction::Status(StatusEvent::PromptEchoUsage)]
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
                ShellAction::Status(StatusEvent::EchoMasked)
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
                ShellAction::Status(StatusEvent::EchoClient)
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
                ShellAction::Status(StatusEvent::EchoCharacter)
            ]
        );
    }

    #[test]
    fn tracks_gmcp_package() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: b"Room.Info {}".to_vec(),
            }),
            [ShellAction::Status(StatusEvent::Gmcp(
                "Room.Info".to_owned()
            ))]
        );
        assert_eq!(engine.gmcp_package(), Some("Room.Info"));
        assert_eq!(engine.last_option(), Some(TelnetOption::Gmcp));
    }

    #[test]
    fn displays_core_goodbye_reason() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: b"Core.Goodbye \"Goodbye, adventurer\"".to_vec(),
            }),
            [
                ShellAction::Print("Goodbye, adventurer".to_owned()),
                ShellAction::Status(StatusEvent::ServerClosing)
            ]
        );
        assert_eq!(engine.gmcp_package(), Some("Core.Goodbye"));
    }

    #[test]
    fn schedules_gmcp_liveness_after_ready() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady)),
            [ShellAction::Status(StatusEvent::Gmcp("ready".to_owned()))]
        );
        assert!(engine.apply(EngineEvent::Tick(0)).is_empty());
        assert_eq!(
            engine.apply(EngineEvent::Tick(PING_INITIAL_DELAY_MS)),
            [ShellAction::SendGmcp("Core.Ping".to_owned())]
        );
        assert_eq!(
            engine.apply(EngineEvent::Tick(PING_INITIAL_DELAY_MS + PING_INTERVAL_MS)),
            [ShellAction::SendGmcp("Core.Ping".to_owned())]
        );
        assert_eq!(
            engine.apply(EngineEvent::Tick(KEEPALIVE_INTERVAL_MS)),
            [
                ShellAction::SendGmcp("Core.KeepAlive".to_owned()),
                ShellAction::SendGmcp("Core.Ping".to_owned())
            ]
        );
    }

    #[test]
    fn reports_ping_rtt_from_core_ping_reply() {
        let mut engine = SessionEngine::new();
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));
        engine.apply(EngineEvent::Tick(0));
        engine.apply(EngineEvent::Tick(PING_INITIAL_DELAY_MS));
        engine.apply(EngineEvent::Clock(PING_INITIAL_DELAY_MS + 25));

        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: b"Core.Ping".to_vec(),
            }),
            [ShellAction::Status(StatusEvent::Ping(25))]
        );
        assert_eq!(engine.last_ping_ms(), Some(25));
        assert_eq!(
            engine.apply(EngineEvent::Tick(PING_INITIAL_DELAY_MS + PING_INTERVAL_MS)),
            [ShellAction::SendGmcp("Core.Ping 25".to_owned())]
        );
    }

    #[test]
    fn parses_char_name_vitals_and_status_vars() {
        let mut engine = SessionEngine::new();
        let actions = engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: b"Char.Name {\"name\":\"Helfric\",\"fullname\":\"Helfric the Man\"}".to_vec(),
        });
        let [ShellAction::CharName(name)] = actions.as_slice() else {
            panic!("expected character name");
        };
        assert_eq!(name.label(), Some("Helfric"));
        assert_eq!(
            engine.char_name().and_then(|name| name.label()),
            Some("Helfric")
        );

        let actions = engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: b"Char.Vitals {\"hp\":71,\"maxhp\":100,\"mana-string\":\"fine\",\"mp\":121}"
                .to_vec(),
        });
        let [ShellAction::Vitals(vitals)] = actions.as_slice() else {
            panic!("expected vitals");
        };
        assert_eq!(vitals.get("hp"), Some(&VitalsValue::Number(71)));
        assert_eq!(
            vitals.get("mana-string"),
            Some(&VitalsValue::Text("fine".to_owned()))
        );
        assert_eq!(
            engine.vitals().and_then(|vitals| vitals.get("hp")).cloned(),
            Some(VitalsValue::Number(71))
        );

        let actions = engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: b"Char.Vitals {\"mana\":80}".to_vec(),
        });
        let [ShellAction::Vitals(vitals)] = actions.as_slice() else {
            panic!("expected merged vitals");
        };
        assert_eq!(vitals.get("hp"), Some(&VitalsValue::Number(71)));
        assert_eq!(vitals.get("mana"), Some(&VitalsValue::Number(80)));

        assert!(
            engine
                .apply_connection(ConnectionEvent::Subnegotiation {
                    option: TelnetOption::Gmcp,
                    payload: b"Char.StatusVars {\"race\":\"Troll\",\"level\":12}".to_vec(),
                })
                .is_empty()
        );
        assert_eq!(
            engine
                .status_vars()
                .and_then(|vars| vars.get("race"))
                .map(String::as_str),
            Some("Troll")
        );
        assert_eq!(
            engine
                .status_vars()
                .and_then(|vars| vars.get("level"))
                .map(String::as_str),
            Some("12")
        );
    }

    #[test]
    fn reports_negotiated_charset() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Charset(CharacterEncoding::Latin1)),
            [ShellAction::Status(StatusEvent::Charset(
                CharacterEncoding::Latin1
            ))]
        );
    }

    #[test]
    fn forwards_transport_status() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Status(
                "MCCP2 compression enabled".to_owned()
            )),
            [ShellAction::Status(StatusEvent::Transport(
                "MCCP2 compression enabled".to_owned()
            ))]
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
                ShellAction::Status(StatusEvent::PasswordInput)
            ]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/quit".to_owned())),
            [ShellAction::Quit]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("hello".to_owned())),
            [
                ShellAction::Readiness(false),
                ShellAction::SubmitInput("hello".to_owned())
            ]
        );
        assert_eq!(
            engine.apply(EngineEvent::SecretInput),
            [ShellAction::Readiness(false), ShellAction::SubmitSecret]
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
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Mssp,
                payload: mssp_payload.to_vec(),
            }),
            [ShellAction::Status(StatusEvent::Mssp { variables: 1 })]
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
            [ShellAction::Status(StatusEvent::Msdp { variables: 1 })]
        );
        assert_eq!(
            engine.msdp().and_then(|msdp| msdp.get("HEALTH")),
            Some(&msdp::MsdpValue::Scalar("100".to_owned()))
        );
    }
}
