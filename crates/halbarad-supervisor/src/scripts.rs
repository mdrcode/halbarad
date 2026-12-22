use std::path::PathBuf;

use halbarad_engine::{EngineAction, TelnetEngine};
use halbarad_script::ScriptedEngine;
use halbarad_shell::Notice;

use super::connection::ConnectionSlot;
use super::notice::usage_notice;

pub(super) async fn load_config_scripts(
    engine: &mut ScriptedEngine<TelnetEngine>,
    connection: &mut ConnectionSlot,
    scripts: &[PathBuf],
    reload_existing: bool,
    notices: &mut Vec<Notice>,
    runtime_actions: &mut Vec<EngineAction>,
) {
    for script in scripts {
        let result = if reload_existing && engine.is_script_loaded(script) {
            engine.reload_script_split(script)
        } else {
            engine.load_script_split(script)
        };
        match result {
            Ok(loaded) => {
                apply_config_load_actions(loaded.actions, connection, notices).await;
                runtime_actions.extend(loaded.callback_actions);
            }
            Err(error) => notices.push(Notice::error(format!("script failed: {error}"))),
        }
    }
}

pub(super) async fn apply_config_load_actions(
    actions: impl IntoIterator<Item = EngineAction>,
    connection: &mut ConnectionSlot,
    notices: &mut Vec<Notice>,
) {
    for action in actions {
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
            EngineAction::Print(text) | EngineAction::Notice(text) => {
                notices.push(Notice::info(text));
            }
            EngineAction::Warning(text) => notices.push(Notice::warning(text)),
            EngineAction::Error(text) => notices.push(Notice::error(text)),
            EngineAction::Usage(command) => notices.push(usage_notice(command)),
            EngineAction::SubmitInput(text) => {
                tracing::warn!(%text, "config script send ignored during load");
                notices.push(Notice::warning(format!(
                    "script send ignored during config load: {text}"
                )));
            }
            // Startup notifications are intentionally dropped; `notify` is runtime-only.
            EngineAction::Notify { .. } => {}
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn config_script_gmcp_is_notice_only_when_disconnected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gmcp.luau");
        std::fs::write(&path, r#"send_gmcp("Char.Vitals {}")"#).unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let mut connection = ConnectionSlot::disconnected();
        let mut notices = Vec::new();

        load_config_scripts(
            &mut engine,
            &mut connection,
            &[path],
            false,
            &mut notices,
            &mut Vec::new(),
        )
        .await;

        assert!(notices.contains(&Notice::warning(
            "script gmcp ignored during config load: Char.Vitals {}"
        )));
    }

    #[tokio::test]
    async fn config_script_send_is_notice_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("send.luau");
        std::fs::write(&path, r#"send("look")"#).unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();

        let mut connection = ConnectionSlot::disconnected();
        let mut notices = Vec::new();

        load_config_scripts(
            &mut engine,
            &mut connection,
            &[path],
            false,
            &mut notices,
            &mut Vec::new(),
        )
        .await;

        assert!(notices.contains(&Notice::warning(
            "script send ignored during config load: look"
        )));
    }
}
