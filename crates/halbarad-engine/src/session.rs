use std::collections::BTreeSet;

use halbarad_connection::ConnectionEvent;
use halbarad_connection::telnet::TelnetOption;
use halbarad_connection::telnet::extensions::{msdp, mssp};
use halbarad_connection::telnet::gmcp;

use crate::MudEngine;
use crate::actions::{ShellAction, StatusEvent};
use crate::events::{EngineEvent, PromptEchoPolicy};
use crate::gmcp::{
    CHAR_NAME, CHAR_STATUS_VARS, CHAR_VITALS, COMM_CHANNEL_LIST, COMM_CHANNEL_TEXT, CharName,
    CharStatusVars, CharVitals, CommChannel, Conditions, GROUP_ADD, GROUP_REMOVE, GROUP_SET,
    GROUP_UPDATE, Group, ROOM_CHARS_ADD, ROOM_CHARS_REMOVE, ROOM_CHARS_SET, ROOM_CHARS_UPDATE,
    RoomChars, comm_channel_enable, parse_char_name, parse_char_status_vars, parse_char_vitals,
    parse_comm_channel_list, parse_comm_text, parse_group_id, parse_group_set, parse_group_update,
    parse_room_char_id, parse_room_char_update, parse_room_chars_set,
};

const KEEPALIVE_INTERVAL_MS: u64 = 60_000;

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
    keepalive_at: Option<u64>,
    char_name: Option<CharName>,
    vitals: Option<CharVitals>,
    status_vars: Option<CharStatusVars>,
    room_chars: RoomChars,
    group: Group,
    conditions: Conditions,
    comm_channels: Vec<CommChannel>,
    comm_enabled: BTreeSet<String>,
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

    pub fn char_name(&self) -> Option<&CharName> {
        self.char_name.as_ref()
    }

    pub fn vitals(&self) -> Option<&CharVitals> {
        self.vitals.as_ref()
    }

    pub fn status_vars(&self) -> Option<&CharStatusVars> {
        self.status_vars.as_ref()
    }

    pub fn room_chars(&self) -> &RoomChars {
        &self.room_chars
    }

    pub fn group(&self) -> &Group {
        &self.group
    }

    pub fn comm_channels(&self) -> &[CommChannel] {
        &self.comm_channels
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
                vec![ShellAction::Status(StatusEvent::Gmcp("ready".to_owned()))]
            }
            ConnectionEvent::GmcpDisabled => {
                self.gmcp_ready = false;
                self.keepalive_at = None;
                self.gmcp_package = None;
                self.char_name = None;
                self.vitals = None;
                self.status_vars = None;
                self.room_chars = RoomChars::default();
                self.group = Group::default();
                self.conditions = Conditions::default();
                self.comm_channels.clear();
                self.comm_enabled.clear();
                vec![
                    ShellAction::CharName(CharName::default()),
                    ShellAction::Vitals(CharVitals::default()),
                    ShellAction::Conditions(Conditions::default()),
                    ShellAction::RoomChars(RoomChars::default()),
                    ShellAction::Status(StatusEvent::Gmcp("disabled".to_owned())),
                ]
            }
            ConnectionEvent::Subnegotiation { option, payload } => {
                self.last_option = Some(option);
                if option == TelnetOption::Gmcp
                    && let Some(message) = gmcp::parse(&payload)
                {
                    self.gmcp_package = Some(message.package.to_owned());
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
                    if message.package.eq_ignore_ascii_case(ROOM_CHARS_SET)
                        && let Some(chars) = parse_room_chars_set(message.json)
                    {
                        self.room_chars.replace(chars);
                        return vec![ShellAction::RoomChars(self.room_chars.clone())];
                    }
                    if message.package.eq_ignore_ascii_case(ROOM_CHARS_ADD)
                        && let Some((id, character)) = parse_room_char_update(message.json)
                    {
                        self.room_chars.insert(id, character);
                        return vec![ShellAction::RoomChars(self.room_chars.clone())];
                    }
                    if message.package.eq_ignore_ascii_case(ROOM_CHARS_UPDATE)
                        && let Some((id, update)) = parse_room_char_update(message.json)
                    {
                        self.room_chars.update(id, update);
                        return vec![ShellAction::RoomChars(self.room_chars.clone())];
                    }
                    if message.package.eq_ignore_ascii_case(ROOM_CHARS_REMOVE)
                        && let Some(id) = parse_room_char_id(message.json)
                    {
                        self.room_chars.remove(id);
                        return vec![ShellAction::RoomChars(self.room_chars.clone())];
                    }
                    if message.package.eq_ignore_ascii_case(COMM_CHANNEL_LIST)
                        && let Some(channels) = parse_comm_channel_list(message.json)
                    {
                        self.comm_channels = channels;
                        let mut actions = Vec::new();
                        for channel in &self.comm_channels {
                            if self.comm_enabled.insert(channel.name.clone()) {
                                actions.push(ShellAction::SendGmcp(comm_channel_enable(
                                    &channel.name,
                                )));
                            }
                        }
                        return actions;
                    }
                    if message.package.eq_ignore_ascii_case(COMM_CHANNEL_TEXT)
                        && let Some(text) = parse_comm_text(message.json)
                    {
                        return vec![ShellAction::CommText(text)];
                    }
                    if message.package.eq_ignore_ascii_case(GROUP_SET)
                        && let Some(group) = parse_group_set(message.json)
                    {
                        self.group.replace(group);
                        return self.group_actions();
                    }
                    if message.package.eq_ignore_ascii_case(GROUP_ADD)
                        && let Some((id, character)) = parse_group_update(message.json)
                    {
                        self.group.insert(id, character);
                        return self.group_actions();
                    }
                    if message.package.eq_ignore_ascii_case(GROUP_UPDATE)
                        && let Some((id, update)) = parse_group_update(message.json)
                    {
                        self.group.update(id, update);
                        return self.group_actions();
                    }
                    if message.package.eq_ignore_ascii_case(GROUP_REMOVE)
                        && let Some(id) = parse_group_id(message.json)
                    {
                        self.group.remove(id);
                        return self.group_actions();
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
        actions
    }

    fn group_actions(&mut self) -> Vec<ShellAction> {
        let conditions = Conditions::from_group(&self.group);
        if conditions == self.conditions {
            return Vec::new();
        }
        self.conditions = conditions.clone();
        vec![ShellAction::Conditions(conditions)]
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
    fn schedules_gmcp_keepalive_after_ready() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady)),
            [ShellAction::Status(StatusEvent::Gmcp("ready".to_owned()))]
        );
        assert!(engine.apply(EngineEvent::Tick(0)).is_empty());
        assert!(
            engine
                .apply(EngineEvent::Tick(KEEPALIVE_INTERVAL_MS - 1))
                .is_empty()
        );
        assert_eq!(
            engine.apply(EngineEvent::Tick(KEEPALIVE_INTERVAL_MS)),
            [ShellAction::SendGmcp("Core.KeepAlive".to_owned())]
        );
        assert_eq!(
            engine.apply(EngineEvent::Tick(KEEPALIVE_INTERVAL_MS * 2)),
            [ShellAction::SendGmcp("Core.KeepAlive".to_owned())]
        );
    }

    #[test]
    fn gmcp_disable_blanks_display_state_and_restarts_channels() {
        let mut engine = SessionEngine::new();
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));
        engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: br#"Char.Name {"name":"Helfric"}"#.to_vec(),
        });
        engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: br#"Char.Vitals {"hp":71,"mood":"wimpy","position":"standing"}"#.to_vec(),
        });
        engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: br#"Char.StatusVars {"level":15}"#.to_vec(),
        });
        engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: br#"Room.Chars.Set [{"id":2,"name":"Guard"}]"#.to_vec(),
        });
        engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: br#"Group.Set [{"id":1,"type":"you","poison":true}]"#.to_vec(),
        });
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: br#"Comm.Channel.List [{"name":"tells"}]"#.to_vec(),
            }),
            [ShellAction::SendGmcp(
                "Comm.Channel.Enable \"tells\"".to_owned()
            )]
        );

        assert_eq!(
            engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpDisabled)),
            [
                ShellAction::CharName(CharName::default()),
                ShellAction::Vitals(CharVitals::default()),
                ShellAction::Conditions(Conditions::default()),
                ShellAction::RoomChars(RoomChars::default()),
                ShellAction::Status(StatusEvent::Gmcp("disabled".to_owned())),
            ]
        );
        assert!(engine.char_name().is_none());
        assert!(engine.vitals().is_none());
        assert!(engine.status_vars().is_none());
        assert!(engine.room_chars().is_empty());
        assert!(engine.group().is_empty());
        assert!(engine.comm_channels().is_empty());
        assert!(engine.gmcp_package().is_none());
        assert!(
            engine
                .apply(EngineEvent::Tick(KEEPALIVE_INTERVAL_MS))
                .is_empty()
        );

        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: br#"Comm.Channel.List [{"name":"tells"}]"#.to_vec(),
            }),
            [ShellAction::SendGmcp(
                "Comm.Channel.Enable \"tells\"".to_owned()
            )]
        );
    }

    #[test]
    fn enables_comm_channels_and_forwards_text() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: br#"Comm.Channel.List [{"caption":"Tells","command":"tell","name":"tells"},{"caption":"Songs","command":"sing","name":"songs"}]"#
                    .to_vec(),
            }),
            [
                ShellAction::SendGmcp("Comm.Channel.Enable \"tells\"".to_owned()),
                ShellAction::SendGmcp("Comm.Channel.Enable \"songs\"".to_owned()),
            ]
        );
        assert_eq!(engine.comm_channels().len(), 2);
        assert!(
            engine
                .apply_connection(ConnectionEvent::Subnegotiation {
                    option: TelnetOption::Gmcp,
                    payload: br#"Comm.Channel.List [{"caption":"Tells","command":"tell","name":"tells"},{"caption":"Songs","command":"sing","name":"songs"}]"#
                        .to_vec(),
                })
                .is_empty()
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: br#"Comm.Channel.Text {"channel":"tells","talker":"Gandalf","talker-type":"ally","text":"Gandalf tells you \"Fly, you fools!\""}"#
                    .to_vec(),
            }),
            [ShellAction::CommText(crate::CommText {
                channel: "tells".to_owned(),
                destination: None,
                talker: "Gandalf".to_owned(),
                talker_type: Some(crate::CommTalkerType::Ally),
                text: "Gandalf tells you \"Fly, you fools!\"".to_owned(),
            })]
        );
    }

    #[test]
    fn tracks_group_and_self_snared() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: br#"Group.Set [{"id":1,"name":"Helfric","type":"you","snared":true,"poison":true}]"#
                    .to_vec(),
            }),
            [ShellAction::Conditions(crate::Conditions {
                snared: true,
                poison: true,
                ..crate::Conditions::default()
            })]
        );
        assert!(
            engine
                .group()
                .self_char()
                .is_some_and(crate::GroupChar::is_snared)
        );
        assert_eq!(engine.group().len(), 1);

        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Gmcp,
                payload: br#"Group.Update {"id":1,"snared":false,"poison":false}"#.to_vec(),
            }),
            [ShellAction::Conditions(crate::Conditions::default())]
        );
        assert!(!engine.group().self_char().unwrap().is_snared());
        assert!(
            engine
                .apply_connection(ConnectionEvent::Subnegotiation {
                    option: TelnetOption::Gmcp,
                    payload: b"Group.Remove 1".to_vec(),
                })
                .is_empty()
        );
        assert!(engine.group().is_empty());
    }

    #[test]
    fn tracks_room_chars_set_add_update_remove() {
        let mut engine = SessionEngine::new();
        let actions = engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: br#"Room.Chars.Set [{"id":7,"name":"Helfric","flags":["snared"]},{"id":9,"name":"a root"}]"#.to_vec(),
        });
        let [ShellAction::RoomChars(chars)] = actions.as_slice() else {
            panic!("expected room chars");
        };
        assert_eq!(chars.len(), 2);
        assert_eq!(engine.room_chars().len(), 2);
        assert_eq!(
            engine
                .room_chars()
                .get(7)
                .and_then(|character| character.get("flags")),
            Some(&crate::RoomValue::Array(vec!["snared".to_owned()]))
        );

        engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload:
                br#"Room.Chars.Update {"id":7,"flags":["unable to quit"],"position":"standing"}"#
                    .to_vec(),
        });
        assert_eq!(
            engine
                .room_chars()
                .get(7)
                .and_then(|character| character.get("name"))
                .cloned(),
            Some(crate::RoomValue::Text("Helfric".to_owned()))
        );
        assert_eq!(
            engine
                .room_chars()
                .get(7)
                .and_then(|character| character.get("flags")),
            Some(&crate::RoomValue::Array(vec!["unable to quit".to_owned()]))
        );

        assert!(matches!(
            engine
                .apply_connection(ConnectionEvent::Subnegotiation {
                    option: TelnetOption::Gmcp,
                    payload: br#"Room.Chars.Add {"id":11,"name":"a bee"}"#.to_vec(),
                })
                .as_slice(),
            [ShellAction::RoomChars(_)]
        ));
        assert_eq!(engine.room_chars().len(), 3);
        assert!(matches!(
            engine
                .apply_connection(ConnectionEvent::Subnegotiation {
                    option: TelnetOption::Gmcp,
                    payload: b"Room.Chars.Remove 9".to_vec(),
                })
                .as_slice(),
            [ShellAction::RoomChars(_)]
        ));
        assert_eq!(engine.room_chars().len(), 2);
        assert!(engine.room_chars().get(9).is_none());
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
