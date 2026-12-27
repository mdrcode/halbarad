use std::path::{Path, PathBuf};

use halbarad_engine::EngineAction;
use halbarad_package::PackageManager;
use halbarad_package::runtime::{
    PackageRuntimeState, add_script_changes, conflict_reason, first_loaded_conflict,
    lifecycle_notice, package_identity, package_loaded_scripts,
};
use halbarad_script::ScriptLoadOutcome;
use halbarad_shell::Notice;

use super::connection::ConnectionSlot;
use super::notice::usage_notice;
use super::script_commands::display_script_path;
use super::session::SessionLifecycle;

pub(super) async fn load_config_scripts(
    session: &mut SessionLifecycle,
    scripts: &[PathBuf],
    script_root: Option<&Path>,
    notices: &mut Vec<Notice>,
    runtime_actions: &mut Vec<EngineAction>,
) {
    for script in scripts {
        let result = session.engine_mut().load_script_split(script);
        match result {
            Ok(loaded) => {
                let ScriptLoadOutcome {
                    loaded: did_load,
                    actions,
                    callback_actions,
                    banner,
                } = loaded;
                if !did_load {
                    continue;
                }
                let identity = display_script_path(script, script_root);
                emit_script_load_actions(
                    actions,
                    callback_actions,
                    &identity,
                    banner.as_deref(),
                    session.connection_mut(),
                    notices,
                    runtime_actions,
                )
                .await;
            }
            Err(error) => notices.push(Notice::error(format!("script failed: {error}"))),
        }
    }
}

pub(super) async fn load_package_scripts(
    packages: Option<&PackageManager>,
    session: &mut SessionLifecycle,
    loaded_packages: &mut PackageRuntimeState,
    notices: &mut Vec<Notice>,
    runtime_actions: &mut Vec<EngineAction>,
) {
    let Some(packages) = packages else {
        return;
    };
    for (alias, result) in packages.resolve_all() {
        let package = match result {
            Ok(package) => package,
            Err(error) => {
                let reason = error.to_string();
                notices.push(Notice::error(format!("package {alias} failed: {reason}")));
                loaded_packages.mark_failed(alias, reason);
                continue;
            }
        };
        if let Some(path) = first_loaded_conflict(session.engine(), &package, &[]) {
            let reason = conflict_reason(&path, loaded_packages);
            notices.push(Notice::warning(format!(
                "package {alias} not loaded: {reason}; run /reset then /packages load {alias}"
            )));
            loaded_packages.mark_failed(alias, reason);
            continue;
        }
        match session
            .engine_mut()
            .apply_script_changes(&add_script_changes(&package), true)
        {
            Ok(outcome) => {
                for applied in outcome.scripts {
                    let identity = package_identity(&alias, &applied.path);
                    let ScriptLoadOutcome {
                        actions,
                        callback_actions,
                        banner,
                        ..
                    } = applied.outcome;
                    emit_script_load_actions(
                        actions,
                        callback_actions,
                        &identity,
                        banner.as_deref(),
                        session.connection_mut(),
                        notices,
                        runtime_actions,
                    )
                    .await;
                }
                if !outcome.trailing_actions.is_empty() {
                    apply_config_load_actions(
                        outcome.trailing_actions,
                        session.connection_mut(),
                        notices,
                        runtime_actions,
                    )
                    .await;
                }
                loaded_packages.mark_loaded(alias, package_loaded_scripts(&package));
            }
            Err(error) => {
                notices.push(Notice::error(format!("package {alias} failed: {error}")));
                loaded_packages.mark_failed(alias, error);
            }
        }
    }
}

async fn emit_script_load_actions(
    mut actions: Vec<EngineAction>,
    callback_actions: Vec<EngineAction>,
    identity: &str,
    banner: Option<&str>,
    connection: &mut ConnectionSlot,
    notices: &mut Vec<Notice>,
    runtime_actions: &mut Vec<EngineAction>,
) {
    actions.push(lifecycle_notice("Loaded", identity, banner));
    apply_config_load_actions(actions, connection, notices, runtime_actions).await;
    runtime_actions.extend(callback_actions);
}

pub(super) async fn apply_config_load_actions(
    actions: impl IntoIterator<Item = EngineAction>,
    connection: &mut ConnectionSlot,
    notices: &mut Vec<Notice>,
    runtime_actions: &mut Vec<EngineAction>,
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
            EngineAction::ScriptOutput(text) => {
                runtime_actions.push(EngineAction::ScriptOutput(text));
            }
            EngineAction::EngineOutput(text) => {
                runtime_actions.push(EngineAction::EngineOutput(text));
            }
            EngineAction::Notice(text) => notices.push(Notice::info(text)),
            EngineAction::Warning(text) => notices.push(Notice::warning(text)),
            EngineAction::Error(text) => notices.push(Notice::error(text)),
            EngineAction::Usage(command) => notices.push(usage_notice(command)),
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
}

#[cfg(test)]
mod tests {
    use halbarad_engine::TelnetEngine;
    use halbarad_script::ScriptedEngine;

    use super::*;

    #[tokio::test]
    async fn config_script_gmcp_is_notice_only_when_disconnected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gmcp.luau");
        std::fs::write(&path, r#"send_gmcp("Char.Vitals {}")"#).unwrap();

        let mut session =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        let mut notices = Vec::new();

        load_config_scripts(&mut session, &[path], None, &mut notices, &mut Vec::new()).await;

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

        let mut session =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        let mut notices = Vec::new();
        let mut runtime_actions = Vec::new();

        load_config_scripts(
            &mut session,
            &[path],
            None,
            &mut notices,
            &mut runtime_actions,
        )
        .await;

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

        let mut session =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        let mut notices = Vec::new();

        load_config_scripts(&mut session, &[path], None, &mut notices, &mut Vec::new()).await;

        assert!(notices.contains(&Notice::warning(
            "script send ignored during config load: look"
        )));
    }
}
