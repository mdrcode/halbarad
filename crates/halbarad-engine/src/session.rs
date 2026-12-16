mod gmcp_session;
mod prompt_policy;

use halbarad_command::{Command, CommandOwner};
use halbarad_connection::telnet::TelnetOption;
use halbarad_connection::telnet::extensions::{msdp, mssp};
use halbarad_connection::{ConnectionEvent, StatusEvent};

use crate::MudEngine;
use crate::actions::EngineAction;
use crate::events::EngineEvent;
use gmcp_session::GmcpSession;
pub use prompt_policy::EchoMode;
use prompt_policy::PromptPolicy;

/// Stateful Telnet session engine.
///
/// This orchestrates readiness, prompt/secret policy, and GMCP lifecycle. It
/// consumes `ConnectionEvent`, `ServerPrompt`, `ServerLine`, `TelnetOption`,
/// and `CharacterEncoding`. Prompt/secret policy lives in `prompt_policy`, GMCP
/// lifecycle in `gmcp_session`, and local commands use the shared command
/// registry. Game semantics belong in Lua scripts.
#[derive(Debug, Default)]
pub struct SessionEngine {
    policy: PromptPolicy,
    gmcp: GmcpSession,
    last_option: Option<TelnetOption>,
}

impl SessionEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear transport-scoped state without touching the engine lifetime.
    pub fn reset_connection(&mut self) {
        self.policy.reset();
        self.gmcp.reset();
        self.last_option = None;
    }

    pub fn is_ready(&self) -> bool {
        self.policy.ready()
    }

    pub fn echo(&self) -> Option<EchoMode> {
        self.policy.echo()
    }

    pub fn gmcp_package(&self) -> Option<&str> {
        self.gmcp.package()
    }

    pub fn msdp(&self) -> Option<&msdp::Msdp> {
        self.gmcp.msdp.as_ref()
    }

    pub fn mssp(&self) -> Option<&mssp::Mssp> {
        self.gmcp.mssp.as_ref()
    }

    pub fn last_option(&self) -> Option<TelnetOption> {
        self.last_option
    }
}

impl MudEngine for SessionEngine {
    type Event = EngineEvent;
    type Action = EngineAction;

    fn reset_connection(&mut self) {
        SessionEngine::reset_connection(self);
    }

    fn apply(&mut self, event: Self::Event) -> Vec<Self::Action> {
        match event {
            EngineEvent::Connection(event) => self.apply_connection(event),
            EngineEvent::Input(line) => {
                tracing::trace!(line = %line, "input");
                self.apply_input(&line)
            }
            EngineEvent::SecretInput => {
                tracing::debug!("secret input");
                self.policy.secret_input()
            }
            EngineEvent::Tick(now) => self.tick(now),
        }
    }
}

impl SessionEngine {
    fn apply_connection(&mut self, event: ConnectionEvent) -> Vec<EngineAction> {
        match event {
            ConnectionEvent::Line(line) => {
                tracing::trace!(line = %line, "server line");
                let secret = self.policy.note_line(&line);
                let mut actions = vec![
                    EngineAction::Readiness(false),
                    EngineAction::ClearPrompt,
                    EngineAction::Print(line.clone()),
                ];
                if secret {
                    actions.push(EngineAction::Secret(true));
                }
                actions
            }
            ConnectionEvent::Chunk(chunk) => vec![EngineAction::StreamChunk(chunk)],
            ConnectionEvent::ServerLine(line) => {
                tracing::trace!(line = %line.text, "server prompt line");
                let secret = self.policy.note_line(&line.text);
                let mut actions = vec![
                    EngineAction::Readiness(false),
                    EngineAction::ClearPrompt,
                    EngineAction::ServerLine(line.clone()),
                ];
                if secret {
                    actions.push(EngineAction::Secret(true));
                }
                actions
            }
            ConnectionEvent::ServerPrompt(prompt) => {
                let mut actions = vec![EngineAction::ServerPrompt(prompt.clone())];
                actions.extend(self.policy.prompt(&prompt.text));
                actions
            }
            ConnectionEvent::Ready => {
                tracing::debug!("server ready");
                self.policy.ready_event()
            }
            ConnectionEvent::Echo { enabled, sga } => self.policy.echo_event(enabled, sga),
            ConnectionEvent::GmcpReady => {
                tracing::debug!("gmcp ready");
                self.gmcp.ready()
            }
            ConnectionEvent::GmcpDisabled => {
                tracing::debug!("gmcp disabled");
                self.gmcp.disabled()
            }
            ConnectionEvent::Subnegotiation { option, payload } => {
                self.last_option = Some(option);
                if let Some(actions) = self.gmcp.handle_subnegotiation(option, &payload) {
                    return actions;
                }
                vec![EngineAction::Status(StatusEvent::Telnet {
                    option: option.to_string(),
                    bytes: payload.len(),
                })]
            }
            ConnectionEvent::Status(status) => {
                vec![EngineAction::Status(StatusEvent::Transport(status))]
            }
            ConnectionEvent::Charset(encoding) => {
                vec![EngineAction::Status(StatusEvent::Charset(
                    encoding.to_string(),
                ))]
            }
        }
    }

    fn tick(&mut self, now: u64) -> Vec<EngineAction> {
        self.gmcp.tick(now)
    }

    fn gmcp_command(&mut self, args: &str) -> Vec<EngineAction> {
        let mut parts = args.split_whitespace();
        let (Some(module), Some(state), None) = (parts.next(), parts.next(), parts.next()) else {
            return vec![EngineAction::Usage(Command::Gmcp)];
        };
        match state {
            "on" => self.gmcp.set_module(module, true),
            "off" => self.gmcp.set_module(module, false),
            _ => vec![EngineAction::Usage(Command::Gmcp)],
        }
    }

    fn apply_input(&mut self, line: &str) -> Vec<EngineAction> {
        if let Some((command, args)) = Command::parse_for(CommandOwner::Engine, line) {
            match command {
                Command::Gmcp => return self.gmcp_command(args),
                Command::Password if args.is_empty() => return self.policy.password_input(),
                Command::Quit if args.is_empty() => return vec![EngineAction::Quit],
                _ => {}
            }
        }
        let mut actions = self.policy.submit();
        actions.push(EngineAction::SubmitInput(line.to_owned()));
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::gmcp_session::KEEPALIVE_INTERVAL_MS;
    use super::*;
    use halbarad_connection::ServerPrompt;
    use halbarad_connection::telnet::CharacterEncoding;

    fn prompt(text: &str) -> ServerPrompt {
        ServerPrompt {
            text: text.to_owned(),
            generation: 1,
        }
    }

    #[test]
    fn password_prompt_is_idempotent_until_a_normal_prompt() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::ServerPrompt(prompt("Account password:"))),
            [
                EngineAction::ServerPrompt(prompt("Account password:")),
                EngineAction::Secret(true)
            ]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::ServerPrompt(prompt("Account password:"))),
            [EngineAction::ServerPrompt(prompt("Account password:"))]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::ServerPrompt(prompt("Account>"))),
            [
                EngineAction::ServerPrompt(prompt("Account>")),
                EngineAction::Secret(false)
            ]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::ServerPrompt(prompt("Account>"))),
            [EngineAction::ServerPrompt(prompt("Account>"))]
        );
    }

    #[test]
    fn secret_submission_leaves_secret_mode() {
        let mut engine = SessionEngine::new();
        engine.apply_connection(ConnectionEvent::ServerPrompt(prompt("Password:")));
        assert_eq!(
            engine.apply(EngineEvent::SecretInput),
            [EngineAction::Readiness(false), EngineAction::SubmitSecret]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::ServerPrompt(prompt("Password:"))),
            [
                EngineAction::ServerPrompt(prompt("Password:")),
                EngineAction::Secret(true)
            ]
        );
    }

    #[test]
    fn secret_prompt_wins_over_echo_character_mode() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::ServerPrompt(prompt("Account password:"))),
            [
                EngineAction::ServerPrompt(prompt("Account password:")),
                EngineAction::Secret(true)
            ]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Echo {
                enabled: true,
                sga: true,
            }),
            [
                EngineAction::Secret(true),
                EngineAction::CharacterMode(false),
                EngineAction::Status(StatusEvent::EchoMasked)
            ]
        );

        let mut engine = SessionEngine::new();
        engine.apply_connection(ConnectionEvent::Echo {
            enabled: true,
            sga: true,
        });
        assert_eq!(
            engine.apply_connection(ConnectionEvent::ServerPrompt(prompt("Account password:"))),
            [
                EngineAction::ServerPrompt(prompt("Account password:")),
                EngineAction::Secret(true),
                EngineAction::CharacterMode(false)
            ]
        );
    }

    #[test]
    fn tracks_ready_and_prompts() {
        let mut engine = SessionEngine::new();
        assert!(!engine.is_ready());
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Ready),
            [EngineAction::Readiness(true)]
        );
        assert!(engine.is_ready());
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Line("hello".to_owned())),
            [
                EngineAction::Readiness(false),
                EngineAction::ClearPrompt,
                EngineAction::Print("hello".to_owned())
            ]
        );
        assert!(!engine.is_ready());
    }

    #[test]
    fn reset_connection_clears_transport_state() {
        let mut engine = SessionEngine::new();
        engine.apply_connection(ConnectionEvent::Ready);
        engine.apply_connection(ConnectionEvent::Echo {
            enabled: true,
            sga: true,
        });
        engine.apply_connection(ConnectionEvent::GmcpReady);
        engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: br#"Room.Info {"name":"On a hill"}"#.to_vec(),
        });
        assert!(engine.is_ready());
        assert!(engine.echo().is_some());
        assert_eq!(engine.gmcp_package(), Some("Room.Info"));
        assert_eq!(engine.last_option(), Some(TelnetOption::Gmcp));

        MudEngine::reset_connection(&mut engine);

        assert!(!engine.is_ready());
        assert!(engine.echo().is_none());
        assert!(engine.gmcp_package().is_none());
        assert!(engine.msdp().is_none());
        assert!(engine.mssp().is_none());
        assert!(engine.last_option().is_none());
    }

    #[test]
    fn maps_chunks_to_stream_actions() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Chunk("partial".to_owned())),
            [EngineAction::StreamChunk("partial".to_owned())]
        );
    }

    #[test]
    fn commands_with_extra_arguments_fall_through_to_submission() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply(EngineEvent::Input("/password extra".to_owned())),
            [
                EngineAction::Readiness(false),
                EngineAction::SubmitInput("/password extra".to_owned())
            ]
        );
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
                EngineAction::Secret(true),
                EngineAction::CharacterMode(false),
                EngineAction::Status(StatusEvent::EchoMasked)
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
                EngineAction::Secret(false),
                EngineAction::CharacterMode(false),
                EngineAction::Status(StatusEvent::EchoClient)
            ]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Echo {
                enabled: true,
                sga: true,
            }),
            [
                EngineAction::Secret(false),
                EngineAction::CharacterMode(true),
                EngineAction::Status(StatusEvent::EchoCharacter)
            ]
        );
    }

    #[test]
    fn raw_gmcp_updates_package_without_typed_actions() {
        let mut engine = SessionEngine::new();
        let actions = engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: br#"Room.Info {"num":123,"name":"On a hill"}"#.to_vec(),
        });
        assert!(actions.is_empty());
        assert_eq!(engine.gmcp_package(), Some("Room.Info"));
        assert_eq!(engine.last_option(), Some(TelnetOption::Gmcp));
    }

    #[test]
    fn gmcp_char_name_maps_to_character_identity_action() {
        let mut engine = SessionEngine::new();
        let actions = engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: br#"Char.Name {"name":"Helfric"}"#.to_vec(),
        });
        assert_eq!(
            actions,
            [EngineAction::GmcpCharName(Some("Helfric".to_owned()))]
        );
        assert_eq!(engine.gmcp_package(), Some("Char.Name"));
    }

    #[test]
    fn gmcp_char_name_clear_and_malformed_payloads() {
        let mut engine = SessionEngine::new();
        let actions = engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: br#"Char.Name {"name":""}"#.to_vec(),
        });
        assert_eq!(actions, [EngineAction::GmcpCharName(None)]);

        let actions = engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: b"Char.Name {not json".to_vec(),
        });
        assert!(actions.is_empty());
    }

    #[test]
    fn toggles_gmcp_module_support() {
        let mut engine = SessionEngine::new();
        let actions = engine.apply(EngineEvent::Input("/gmcp Room.Chars off".to_owned()));
        assert!(actions.contains(&EngineAction::SendGmcp(
            "Core.Supports.Remove [\"Room.Chars\"]".to_owned()
        )));
        assert!(actions.contains(&EngineAction::Notice("gmcp Room.Chars: off".to_owned())));

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: br#"Room.Chars.Set [{"id":1,"name":"guard"}]"#.to_vec(),
        }));
        assert!(actions.is_empty());
        assert_eq!(engine.gmcp_package(), Some("Room.Chars.Set"));

        let actions = engine.apply(EngineEvent::Input("/gmcp Room.Chars on".to_owned()));
        assert!(actions.contains(&EngineAction::SendGmcp(
            "Core.Supports.Add [\"Room.Chars 1\"]".to_owned()
        )));

        let actions = engine.apply(EngineEvent::Input("/gmcp Core off".to_owned()));
        assert_eq!(
            actions,
            [EngineAction::Warning(
                "gmcp: Core cannot be disabled".to_owned()
            )]
        );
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
                EngineAction::Print("Goodbye, adventurer".to_owned()),
                EngineAction::Status(StatusEvent::ServerClosing)
            ]
        );
        assert_eq!(engine.gmcp_package(), Some("Core.Goodbye"));
    }

    #[test]
    fn schedules_gmcp_keepalive_after_ready() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady)),
            [EngineAction::Status(StatusEvent::Gmcp("ready".to_owned()))]
        );
        assert!(engine.apply(EngineEvent::Tick(0)).is_empty());
        assert!(
            engine
                .apply(EngineEvent::Tick(KEEPALIVE_INTERVAL_MS - 1))
                .is_empty()
        );
        assert_eq!(
            engine.apply(EngineEvent::Tick(KEEPALIVE_INTERVAL_MS)),
            [EngineAction::SendGmcp("Core.KeepAlive".to_owned())]
        );
        assert_eq!(
            engine.apply(EngineEvent::Tick(KEEPALIVE_INTERVAL_MS * 2)),
            [EngineAction::SendGmcp("Core.KeepAlive".to_owned())]
        );
    }

    #[test]
    fn gmcp_disable_resets_lifecycle() {
        let mut engine = SessionEngine::new();
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));
        engine.apply_connection(ConnectionEvent::Subnegotiation {
            option: TelnetOption::Gmcp,
            payload: br#"Room.Info {"name":"On a hill"}"#.to_vec(),
        });
        assert_eq!(engine.gmcp_package(), Some("Room.Info"));
        assert_eq!(
            engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpDisabled)),
            [EngineAction::Status(StatusEvent::Gmcp(
                "disabled".to_owned()
            ))]
        );
        assert!(engine.gmcp_package().is_none());
        assert!(
            engine
                .apply(EngineEvent::Tick(KEEPALIVE_INTERVAL_MS))
                .is_empty()
        );
    }

    #[test]
    fn reports_negotiated_charset() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Charset(CharacterEncoding::Latin1)),
            [EngineAction::Status(StatusEvent::Charset(
                CharacterEncoding::Latin1.to_string()
            ))]
        );
    }

    #[test]
    fn reports_unknown_subnegotiation_as_display_text() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Other(99),
                payload: vec![1, 2, 3],
            }),
            [EngineAction::Status(StatusEvent::Telnet {
                option: "OPTION(99)".to_owned(),
                bytes: 3
            })]
        );
    }

    #[test]
    fn forwards_transport_status() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Status(
                "MCCP2 compression enabled".to_owned()
            )),
            [EngineAction::Status(StatusEvent::Transport(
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
                EngineAction::ClearPrompt,
                EngineAction::Secret(true),
                EngineAction::Status(StatusEvent::PasswordInput)
            ]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/quit".to_owned())),
            [EngineAction::Quit]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("hello".to_owned())),
            [
                EngineAction::Readiness(false),
                EngineAction::SubmitInput("hello".to_owned())
            ]
        );
        assert_eq!(
            engine.apply(EngineEvent::SecretInput),
            [EngineAction::Readiness(false), EngineAction::SubmitSecret]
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
            b'M',
            b'U',
            b'M',
            b'E',
        ];
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Mssp,
                payload: mssp_payload.to_vec(),
            }),
            [EngineAction::Status(StatusEvent::Mssp { variables: 1 })]
        );
        assert_eq!(
            engine.mssp().and_then(|mssp| mssp.get("NAME")),
            Some(["MUME".to_owned()].as_slice())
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
            [EngineAction::Status(StatusEvent::Msdp { variables: 1 })]
        );
        assert_eq!(
            engine.msdp().and_then(|msdp| msdp.get("HEALTH")),
            Some(&msdp::MsdpValue::Scalar("100".to_owned()))
        );
    }
}
