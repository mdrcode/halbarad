use halbarad_engine::EngineAction;
use halbarad_script::{ConfigLoadEffect, ConfigLoadOrigin, ConfigLoadOutcome};
use halbarad_shell::Notice;

use super::connection::ConnectionSlot;
use super::package_output::format_package_outcome;

pub(super) async fn apply_config_load_outcome(
    outcome: ConfigLoadOutcome,
    connection: &mut ConnectionSlot,
    notices: &mut Vec<Notice>,
    runtime_actions: &mut Vec<EngineAction>,
) {
    runtime_actions.extend(outcome.leading_actions);
    for effect in outcome.effects {
        match effect {
            ConfigLoadEffect::Package(outcome) => {
                apply_config_load_action(
                    format_package_outcome(outcome),
                    connection,
                    notices,
                    runtime_actions,
                )
                .await;
            }
            ConfigLoadEffect::Action { origin, action } => match origin {
                ConfigLoadOrigin::Script => {
                    apply_config_load_action(action, connection, notices, runtime_actions).await;
                }
                ConfigLoadOrigin::Callback => runtime_actions.push(action),
            },
        }
    }
    runtime_actions.extend(outcome.trailing_actions);
}

async fn apply_config_load_action(
    action: EngineAction,
    connection: &mut ConnectionSlot,
    notices: &mut Vec<Notice>,
    runtime_actions: &mut Vec<EngineAction>,
) {
    match action {
        EngineAction::SendGmcp(message) => {
            if connection.is_connected() {
                if let Err(error) = connection.send_gmcp(&message).await {
                    notices.push(Notice::warning(format!("script gmcp failed: {error}")));
                }
            } else {
                tracing::warn!(%message, "config script gmcp ignored during load");
                notices.push(Notice::warning(format!(
                    "script gmcp ignored during config load: {message}"
                )));
            }
        }
        EngineAction::ScriptOutput(text) => {
            runtime_actions.push(EngineAction::ScriptOutput(text));
        }
        EngineAction::EngineOutput(text) => {
            runtime_actions.push(EngineAction::EngineOutput(text));
        }
        EngineAction::Notice(text) => notices.push(Notice::info(text)),
        EngineAction::Warning(text) => notices.push(Notice::warning(text)),
        EngineAction::Error(text) => notices.push(Notice::error(text)),
        EngineAction::SubmitInput(text) => {
            tracing::warn!(%text, "config script send ignored during load");
            notices.push(Notice::warning(format!(
                "script send ignored during config load: {text}"
            )));
        }
        EngineAction::ReplaceHints(hints) => {
            runtime_actions.push(EngineAction::ReplaceHints(hints));
        }
        EngineAction::SetCharacter(name) => {
            runtime_actions.push(EngineAction::SetCharacter(name));
        }
        EngineAction::ClearCharacter => {
            runtime_actions.push(EngineAction::ClearCharacter);
        }
        // Startup notifications are intentionally dropped; `notify` is runtime-only.
        EngineAction::Notify { .. } => {}
        action @ (EngineAction::ServerPrompt(_)
        | EngineAction::ServerLine(_)
        | EngineAction::ClearPrompt
        | EngineAction::Readiness(_)
        | EngineAction::Secret(_)
        | EngineAction::CharacterMode(_)
        | EngineAction::SubmitSecret) => {
            tracing::warn!(?action, "session engine action ignored during script load");
        }
    }
}

#[cfg(test)]
mod tests {
    use halbarad_engine::TelnetEngine;
    use halbarad_script::ScriptedEngine;

    use super::*;
    use crate::session::SessionLifecycle;

    async fn load_config_script(path: std::path::PathBuf) -> (Vec<Notice>, Vec<EngineAction>) {
        let mut session =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        let outcome = session.engine_mut().load_startup(&[path], None);
        let mut notices = Vec::new();
        let mut runtime_actions = Vec::new();
        apply_config_load_outcome(
            outcome,
            session.connection_mut(),
            &mut notices,
            &mut runtime_actions,
        )
        .await;
        (notices, runtime_actions)
    }

    #[tokio::test]
    async fn config_script_gmcp_is_notice_only_when_disconnected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gmcp.luau");
        std::fs::write(&path, r#"send_gmcp("Char.Vitals {}")"#).unwrap();

        let (notices, _) = load_config_script(path).await;

        assert!(notices.contains(&Notice::warning(
            "script gmcp ignored during config load: Char.Vitals {}"
        )));
    }

    #[tokio::test]
    async fn config_script_completion_hints_are_routed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hints.luau");
        std::fs::write(
            &path,
            r#"completions.replace_hints({ { text = "door", commands = { "open" } } })"#,
        )
        .unwrap();

        let (_, runtime_actions) = load_config_script(path).await;

        assert_eq!(
            runtime_actions,
            [EngineAction::ReplaceHints(vec![
                halbarad_engine::CompletionHint {
                    text: "door".to_owned(),
                    commands: vec!["open".to_owned()],
                }
            ])]
        );
    }

    #[tokio::test]
    async fn config_script_send_is_notice_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("send.luau");
        std::fs::write(&path, r#"send("look")"#).unwrap();

        let (notices, _) = load_config_script(path).await;

        assert!(notices.contains(&Notice::warning(
            "script send ignored during config load: look"
        )));
    }
}
