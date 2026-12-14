use std::error::Error;
use std::path::PathBuf;

use halbarad::{EngineAction, MudConnection, Notice, ScriptedEngine};

use super::AppEngine;
use super::connection::AppConnection;

pub(super) fn load_config_scripts(
    runtime: &tokio::runtime::Runtime,
    engine: &mut AppEngine,
    connection: &mut AppConnection,
    scripts: &[PathBuf],
    reload_existing: bool,
    notices: &mut Vec<Notice>,
) {
    for script in scripts {
        let result = if reload_existing && engine.is_script_loaded(script) {
            engine.reload_script(script)
        } else {
            engine.load_script(script)
        };
        match result {
            Ok(actions) => {
                for action in actions {
                    match action {
                        EngineAction::SendGmcp(message) => {
                            if let Err(error) = runtime.block_on(connection.send_gmcp(&message)) {
                                notices
                                    .push(Notice::warning(format!("script gmcp failed: {error}")));
                            }
                        }
                        EngineAction::Print(text) | EngineAction::Notice(text) => {
                            notices.push(Notice::info(text));
                        }
                        EngineAction::Warning(text) => notices.push(Notice::warning(text)),
                        EngineAction::Error(text) => notices.push(Notice::error(text)),
                        EngineAction::Usage(command) => {
                            notices.push(Notice::warning(format!("usage: {}", command.usage())));
                        }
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
            Err(error) => notices.push(Notice::error(format!("script failed: {error}"))),
        }
    }
}

pub(super) fn scripted<E>(engine: E) -> Result<ScriptedEngine<E>, Box<dyn Error>> {
    ScriptedEngine::new(engine)
        .map_err(|error| Box::new(std::io::Error::other(error.to_string())) as Box<dyn Error>)
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad::SessionEngine;
    use halbarad::demo::InMemoryConnection;

    #[test]
    fn config_script_send_is_notice_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("send.luau");
        std::fs::write(&path, r#"send("look")"#).unwrap();

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let mut engine = scripted(SessionEngine::new()).unwrap();
        let mut connection = AppConnection::InMemory(InMemoryConnection::new());
        let mut notices = Vec::new();

        load_config_scripts(
            &runtime,
            &mut engine,
            &mut connection,
            &[path],
            false,
            &mut notices,
        );

        assert!(notices.contains(&Notice::warning(
            "script send ignored during config load: look"
        )));
    }
}
