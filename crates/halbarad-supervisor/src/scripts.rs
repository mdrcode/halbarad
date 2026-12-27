use std::path::{Path, PathBuf};

use halbarad_engine::EngineAction;
use halbarad_package::PackageManager;
use halbarad_script::ScriptChange;
use halbarad_shell::Notice;

use super::connection::ConnectionSlot;
use super::notice::usage_notice;
use super::package_state::{LoadedScript, PackageRuntimeState, ScriptIdentity};
use super::script_commands::{display_script_path, lifecycle_notice};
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
                if !loaded.loaded {
                    continue;
                }
                let mut actions = loaded.actions;
                actions.push(lifecycle_notice(
                    "Loaded",
                    &display_script_path(script, script_root),
                    loaded.banner.as_deref(),
                ));
                apply_config_load_actions(
                    actions,
                    session.connection_mut(),
                    notices,
                    runtime_actions,
                )
                .await;
                runtime_actions.extend(loaded.callback_actions);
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
        let loaded_paths = session.engine().loaded_script_paths_in_order();
        if let Some(path) = package
            .scripts
            .iter()
            .map(|script| &script.path)
            .find(|path| loaded_paths.contains(path))
        {
            let identity = ScriptIdentity::for_loaded_path(path, loaded_packages);
            let reason = format!("script already loaded: {identity}");
            notices.push(Notice::warning(format!(
                "package {alias} not loaded: {reason}; run /reset then /packages load {alias}"
            )));
            loaded_packages.mark_failed(alias, reason);
            continue;
        }
        let changes = package
            .scripts
            .iter()
            .map(|script| ScriptChange {
                old_path: None,
                new_path: Some(script.path.clone()),
            })
            .collect::<Vec<_>>();
        match session.engine_mut().apply_script_changes(&changes, true) {
            Ok(outcome) => {
                for applied in outcome.scripts {
                    let identity = ScriptIdentity::package(&alias, &applied.path);
                    let mut actions = applied.outcome.actions;
                    actions.push(lifecycle_notice(
                        "Loaded",
                        &identity.to_string(),
                        applied.outcome.banner.as_deref(),
                    ));
                    apply_config_load_actions(
                        actions,
                        session.connection_mut(),
                        notices,
                        runtime_actions,
                    )
                    .await;
                    runtime_actions.extend(applied.outcome.callback_actions);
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
                let scripts = package
                    .scripts
                    .iter()
                    .map(|script| LoadedScript {
                        name: script.name.clone(),
                        path: script.path.clone(),
                    })
                    .collect();
                loaded_packages.mark_loaded(alias, scripts);
            }
            Err(error) => {
                notices.push(Notice::error(format!("package {alias} failed: {error}")));
                loaded_packages.mark_failed(alias, error);
            }
        }
    }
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
            _ => {}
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
