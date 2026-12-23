use halbarad_command::{Command, CommandOwner};
use halbarad_connection::telnet::TelnetOption;
use halbarad_connection::telnet::extensions::{msdp, mssp};
use halbarad_connection::{ConnectionEvent, StatusEvent};

use super::gmcp_session::GmcpSession;
use super::prompt_policy::{EchoMode, PromptPolicy};
use crate::Engine;
use crate::actions::EngineAction;
use crate::events::EngineEvent;

/// Stateful Telnet session engine.
///
/// This orchestrates readiness, prompt/secret policy, and GMCP lifecycle. It
/// consumes `ConnectionEvent`, `ServerPrompt`, `ServerLine`, `TelnetOption`,
/// and `CharacterEncoding`. Prompt/secret policy lives in `prompt_policy`, GMCP
/// lifecycle in `gmcp_session`, and local commands use the shared command
/// registry. Game semantics belong in Lua scripts.
#[derive(Debug, Default)]
pub struct TelnetEngine {
    policy: PromptPolicy,
    gmcp: GmcpSession,
    last_option: Option<TelnetOption>,
}

impl TelnetEngine {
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

impl Engine for TelnetEngine {
    fn reset_connection(&mut self) {
        TelnetEngine::reset_connection(self);
    }

    fn apply(&mut self, event: EngineEvent) -> Vec<EngineAction> {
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

impl TelnetEngine {
    fn apply_connection(&mut self, event: ConnectionEvent) -> Vec<EngineAction> {
        match event {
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
            ConnectionEvent::GmcpReady { .. } => self.gmcp.ready(),
            ConnectionEvent::GmcpDisabled => self.gmcp.disabled(),
            ConnectionEvent::Gmcp { module, raw, json } => {
                self.last_option = Some(TelnetOption::Gmcp);
                self.gmcp.handle_gmcp(&module, &raw, json.as_ref())
            }
            ConnectionEvent::Subnegotiation { option, payload } => {
                self.last_option = Some(option);
                if let Some(actions) = self.gmcp.handle_subnegotiation(option, &payload) {
                    return actions;
                }
                let bytes = payload.len();
                tracing::trace!(
                    option = %option,
                    bytes,
                    "unhandled telnet subnegotiation"
                );
                vec![EngineAction::Status(StatusEvent::Telnet {
                    option: option.to_string(),
                    bytes,
                })]
            }
            ConnectionEvent::Compression { enabled, option } => {
                tracing::debug!(
                    enabled = enabled,
                    option = option.name(),
                    "compression changed"
                );
                vec![EngineAction::Status(StatusEvent::Compression {
                    enabled,
                    option: option.name().to_owned(),
                })]
            }
            ConnectionEvent::ProtocolError(message) => {
                tracing::warn!(error = %message, "telnet protocol error");
                vec![EngineAction::Warning(format!("telnet error: {message}"))]
            }
            ConnectionEvent::Charset(encoding) => {
                tracing::debug!(encoding = %encoding, "charset negotiated");
                vec![EngineAction::Status(StatusEvent::Charset(
                    encoding.to_string(),
                ))]
            }
        }
    }

    fn tick(&mut self, now: u64) -> Vec<EngineAction> {
        self.gmcp.tick(now)
    }

    fn apply_input(&mut self, line: &str) -> Vec<EngineAction> {
        if let Some((Command::Password, args)) = Command::parse_for(CommandOwner::Engine, line)
            && args.is_empty()
        {
            return self.policy.password_input();
        }
        let mut actions = self.policy.submit();
        actions.push(EngineAction::SubmitInput(line.to_owned()));
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::super::gmcp_session::KEEPALIVE_INTERVAL_MS;
    use super::*;
    use halbarad_connection::telnet::CharacterEncoding;
    use halbarad_connection::{ServerLine, ServerPrompt};

    fn prompt(text: &str) -> ServerPrompt {
        ServerPrompt {
            text: text.to_owned(),
            generation: 1,
        }
    }

    fn gmcp(payload: &str) -> ConnectionEvent {
        ConnectionEvent::gmcp(payload.as_bytes()).unwrap()
    }

    #[test]
    fn password_prompt_is_idempotent_until_a_normal_prompt() {
        let mut engine = TelnetEngine::new();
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
        let mut engine = TelnetEngine::new();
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
        let mut engine = TelnetEngine::new();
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

        let mut engine = TelnetEngine::new();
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
        let mut engine = TelnetEngine::new();
        assert!(!engine.is_ready());
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Ready),
            [EngineAction::Readiness(true)]
        );
        assert!(engine.is_ready());
        assert_eq!(
            engine.apply_connection(ConnectionEvent::ServerLine(ServerLine {
                text: "hello".to_owned(),
                generation: 1,
            })),
            [
                EngineAction::Readiness(false),
                EngineAction::ClearPrompt,
                EngineAction::ServerLine(ServerLine {
                    text: "hello".to_owned(),
                    generation: 1,
                })
            ]
        );
        assert!(!engine.is_ready());
    }

    #[test]
    fn reset_connection_clears_transport_state() {
        let mut engine = TelnetEngine::new();
        engine.apply_connection(ConnectionEvent::Ready);
        engine.apply_connection(ConnectionEvent::Echo {
            enabled: true,
            sga: true,
        });
        engine.apply_connection(ConnectionEvent::GmcpReady {
            advertised_specs: Vec::new(),
        });
        engine.apply_connection(gmcp(r#"Room.Info {"name":"On a hill"}"#));
        assert!(engine.is_ready());
        assert!(engine.echo().is_some());
        assert_eq!(engine.last_option(), Some(TelnetOption::Gmcp));

        Engine::reset_connection(&mut engine);

        assert!(!engine.is_ready());
        assert!(engine.echo().is_none());
        assert!(engine.msdp().is_none());
        assert!(engine.mssp().is_none());
        assert!(engine.last_option().is_none());
    }

    #[test]
    fn commands_with_extra_arguments_fall_through_to_submission() {
        let mut engine = TelnetEngine::new();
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
        let mut engine = TelnetEngine::new();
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
    fn raw_gmcp_updates_last_option_without_actions() {
        let mut engine = TelnetEngine::new();
        let actions = engine.apply_connection(gmcp(r#"Room.Info {"num":123,"name":"On a hill"}"#));
        assert!(actions.is_empty());
        assert_eq!(engine.last_option(), Some(TelnetOption::Gmcp));
    }

    #[test]
    fn gmcp_char_name_maps_to_character_identity_action() {
        let mut engine = TelnetEngine::new();
        let actions = engine.apply_connection(gmcp(r#"Char.Name {"name":"Helfric"}"#));
        assert_eq!(
            actions,
            [EngineAction::GmcpCharName(Some("Helfric".to_owned()))]
        );
    }

    #[test]
    fn gmcp_char_name_clear_and_malformed_payloads() {
        let mut engine = TelnetEngine::new();
        let actions = engine.apply_connection(gmcp(r#"Char.Name {"name":""}"#));
        assert_eq!(actions, [EngineAction::GmcpCharName(None)]);

        let actions = engine.apply_connection(gmcp("Char.Name {not json"));
        assert!(actions.is_empty());
    }

    #[test]
    fn displays_core_goodbye_reason() {
        let mut engine = TelnetEngine::new();
        assert_eq!(
            engine.apply_connection(gmcp(r#"Core.Goodbye "Goodbye, adventurer""#)),
            [
                EngineAction::EngineOutput("Goodbye, adventurer\n".to_owned()),
                EngineAction::Status(StatusEvent::ServerClosing)
            ]
        );
    }

    #[test]
    fn schedules_gmcp_keepalive_after_ready() {
        let mut engine = TelnetEngine::new();
        assert_eq!(
            engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady {
                advertised_specs: Vec::new()
            })),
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
        let mut engine = TelnetEngine::new();
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady {
            advertised_specs: Vec::new(),
        }));
        engine.apply_connection(gmcp(r#"Room.Info {"name":"On a hill"}"#));
        assert_eq!(
            engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpDisabled)),
            [EngineAction::Status(StatusEvent::Gmcp(
                "disabled".to_owned()
            ))]
        );
        assert!(
            engine
                .apply(EngineEvent::Tick(KEEPALIVE_INTERVAL_MS))
                .is_empty()
        );
    }

    #[test]
    fn reports_negotiated_charset() {
        let mut engine = TelnetEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Charset(CharacterEncoding::Latin1)),
            [EngineAction::Status(StatusEvent::Charset(
                CharacterEncoding::Latin1.to_string()
            ))]
        );
    }

    #[test]
    fn reports_unknown_subnegotiation_as_display_text() {
        let mut engine = TelnetEngine::new();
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
    fn forwards_compression_status_and_warns_on_protocol_errors() {
        let mut engine = TelnetEngine::new();
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Compression {
                enabled: true,
                option: TelnetOption::Mccp2,
            }),
            [EngineAction::Status(StatusEvent::Compression {
                enabled: true,
                option: "MCCP2".to_owned(),
            })]
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::ProtocolError(
                "decompression failed".to_owned()
            )),
            [EngineAction::Warning(
                "telnet error: decompression failed".to_owned()
            )]
        );
    }

    #[test]
    fn routes_input_commands_and_submissions() {
        let mut engine = TelnetEngine::new();
        assert_eq!(
            engine.apply(EngineEvent::Input("/password".to_owned())),
            [
                EngineAction::ClearPrompt,
                EngineAction::Secret(true),
                EngineAction::Status(StatusEvent::PasswordInput)
            ]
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
        let mut engine = TelnetEngine::new();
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

        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Mssp,
                payload: vec![mssp::VAR],
            }),
            []
        );
        assert_eq!(
            engine.apply_connection(ConnectionEvent::Subnegotiation {
                option: TelnetOption::Msdp,
                payload: vec![msdp::VAR, b'B', b'A', b'D'],
            }),
            []
        );
        assert_eq!(
            engine.mssp().and_then(|mssp| mssp.get("NAME")),
            Some(["MUME".to_owned()].as_slice())
        );
        assert_eq!(
            engine.msdp().and_then(|msdp| msdp.get("HEALTH")),
            Some(&msdp::MsdpValue::Scalar("100".to_owned()))
        );
    }
}
