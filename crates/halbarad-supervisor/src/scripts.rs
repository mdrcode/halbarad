use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use halbarad_engine::EngineAction;
use halbarad_package::PackageManager;
use halbarad_shell::Notice;

use super::connection::ConnectionSlot;
use super::notice::usage_notice;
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
    loaded_packages: &mut BTreeMap<String, PathBuf>,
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
                notices.push(Notice::error(format!("package {alias} failed: {error}")));
                continue;
            }
        };
        let result = session.engine_mut().load_script_split(&package.entry);
        match result {
            Ok(loaded) => {
                if !loaded.loaded {
                    continue;
                }
                loaded_packages.insert(alias.clone(), package.entry.clone());
                let mut actions = loaded.actions;
                actions.push(lifecycle_notice(
                    "Loaded",
                    &format!("{alias} ({})", package.entry.display()),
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
            Err(error) => notices.push(Notice::error(format!("package {alias} failed: {error}"))),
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
