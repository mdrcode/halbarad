use halbarad_connection::ConnectionEvent;
use halbarad_engine::{EngineEvent, MudEngine, ShellAction, StatusEvent};

use crate::command::ScriptCommand;
use crate::{ScriptAction, ScriptEvent, ScriptHost};

/// Engine decorator that gives a `ScriptHost` every engine event.
pub struct ScriptedEngine<E> {
    engine: E,
    host: ScriptHost,
}

impl<E> ScriptedEngine<E> {
    pub fn command_help() -> Vec<String> {
        crate::command::script_command_help()
    }

    pub fn command_names() -> impl Iterator<Item = &'static str> {
        crate::command::script_command_names()
    }

    pub fn new(engine: E) -> anyhow::Result<Self> {
        Ok(Self {
            engine,
            host: ScriptHost::new()?,
        })
    }

    #[cfg(test)]
    pub(crate) fn host_mut(&mut self) -> &mut ScriptHost {
        &mut self.host
    }

    fn script_event(&self, event: &EngineEvent) -> Option<ScriptEvent> {
        match event {
            EngineEvent::Connection(event) => match event {
                ConnectionEvent::Line(text) => Some(ScriptEvent::Line(text.clone())),
                ConnectionEvent::ServerLine(line) => Some(ScriptEvent::Line(line.text.clone())),
                ConnectionEvent::ServerPrompt(prompt) => {
                    Some(ScriptEvent::Prompt(prompt.text.clone()))
                }
                ConnectionEvent::Subnegotiation { option, payload }
                    if *option == halbarad_connection::telnet::TelnetOption::Gmcp =>
                {
                    let text = String::from_utf8_lossy(payload);
                    let (module, payload) = text
                        .split_once(' ')
                        .map_or((text.as_ref(), ""), |(module, payload)| (module, payload));
                    Some(ScriptEvent::Gmcp {
                        module: module.to_owned(),
                        payload: payload.to_owned(),
                    })
                }
                ConnectionEvent::GmcpReady => Some(ScriptEvent::GmcpReady),
                ConnectionEvent::GmcpDisabled => Some(ScriptEvent::GmcpDisabled),
                _ => None,
            },
            // Aliases run before this conversion; input is never a trigger event.
            EngineEvent::Input(_) => None,
            EngineEvent::Tick(now) => Some(ScriptEvent::Tick(*now)),
            EngineEvent::SecretInput => None,
        }
    }
}

impl<E> MudEngine for ScriptedEngine<E>
where
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
{
    type Event = EngineEvent;
    type Action = ShellAction;

    fn apply(&mut self, event: Self::Event) -> Vec<Self::Action> {
        if let EngineEvent::Input(line) = &event {
            if let Some(actions) = self.script_command(line) {
                return actions;
            }
            if let Some(actions) = self.host.on_input(line) {
                return actions.into_iter().map(map_action).collect();
            }
        }

        let script_event = self.script_event(&event);
        let script_actions = script_event
            .as_ref()
            .map(|event| self.host.on_event(event))
            .unwrap_or_default();

        let mut actions = self.engine.apply(event);
        actions.extend(script_actions.into_iter().map(map_action));
        actions
    }
}

impl<E> ScriptedEngine<E> {
    fn script_command(&mut self, line: &str) -> Option<Vec<ShellAction>> {
        let (ScriptCommand::Load, path) = ScriptCommand::parse(line)?;
        if path.is_empty() {
            return Some(vec![ShellAction::Status(StatusEvent::Text(
                ScriptCommand::Load.usage(),
            ))]);
        }
        Some(match self.host.load(path) {
            Ok(()) => {
                let mut actions = self
                    .host
                    .take_actions()
                    .into_iter()
                    .map(map_action)
                    .collect::<Vec<_>>();
                actions.push(ShellAction::Status(StatusEvent::Text(format!(
                    "loaded {path}"
                ))));
                actions
            }
            Err(error) => {
                tracing::error!(path = %path, %error, "script load failed");
                vec![ShellAction::Status(StatusEvent::Text(format!(
                    "load failed: {error}"
                )))]
            }
        })
    }
}

fn map_action(action: ScriptAction) -> ShellAction {
    match action {
        ScriptAction::Print(text) => ShellAction::Print(text),
        ScriptAction::SendInput(text) => ShellAction::SubmitInput(text),
        ScriptAction::SendGmcp(text) => ShellAction::SendGmcp(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_engine::SessionEngine;

    #[test]
    fn script_actions_are_appended_to_engine_actions() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"
                    trigger_literal("hello", function()
                        echo("script")
                        send("look")
                    end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));

        assert!(actions.contains(&ShellAction::Print("script".to_owned())));
        assert!(actions.contains(&ShellAction::SubmitInput("look".to_owned())));
    }

    #[test]
    fn load_command_loads_a_file_without_reaching_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            "trigger_literal('hello', function() echo('loaded') end)",
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        let actions = engine.apply(EngineEvent::Input(format!("/load {}", path.display())));
        assert!(matches!(
            actions.as_slice(),
            [ShellAction::Status(StatusEvent::Text(text))] if text.starts_with("loaded ")
        ));

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));
        assert!(actions.contains(&ShellAction::Print("loaded".to_owned())));
    }

    #[test]
    fn reconnect_keeps_host_state_and_new_engine_is_fresh() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "state.luau",
                r#"
                    counter = (counter or 0)
                    trigger_literal("go", function()
                        counter = counter + 1
                        echo(tostring(counter))
                    end)
                "#,
            )
            .unwrap();

        let line = || EngineEvent::Connection(ConnectionEvent::Line("go".to_owned()));
        assert!(
            engine
                .apply(line())
                .contains(&ShellAction::Print("1".to_owned()))
        );
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpDisabled));
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));
        assert!(
            engine
                .apply(line())
                .contains(&ShellAction::Print("2".to_owned()))
        );

        let mut fresh = ScriptedEngine::new(SessionEngine::new()).unwrap();
        let actions = fresh.apply(line());
        assert!(!actions.contains(&ShellAction::Print("1".to_owned())));
        assert!(!actions.contains(&ShellAction::Print("2".to_owned())));
    }

    #[test]
    fn secret_input_does_not_reach_script_triggers() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "secret.luau",
                r#"trigger_literal("hunter2", function() echo("leak") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::SecretInput);
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, ShellAction::Print(text) if text == "leak"))
        );
    }

    #[test]
    fn load_command_forwards_gmcp_registration_actions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gmcp.luau");
        std::fs::write(&path, r#"gmcp.register("Room")"#).unwrap();

        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        let actions = engine.apply(EngineEvent::Input(format!("/load {}", path.display())));
        assert!(actions.contains(&ShellAction::SendGmcp(
            "Core.Supports.Add [\"Room 1\"]".to_owned()
        )));
    }

    #[test]
    fn failed_load_preserves_existing_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good.luau");
        let bad = dir.path().join("bad.luau");
        std::fs::write(
            &good,
            r#"trigger_literal("good", function() echo("ok") end)"#,
        )
        .unwrap();
        std::fs::write(&bad, r#"trigger_literal("bad", function() end"#).unwrap();

        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine.apply(EngineEvent::Input(format!("/load {}", good.display())));

        let actions = engine.apply(EngineEvent::Input(format!("/load {}", bad.display())));
        assert!(matches!(
            actions.as_slice(),
            [ShellAction::Status(StatusEvent::Text(text))] if text.starts_with("load failed:")
        ));

        assert!(
            engine
                .apply(EngineEvent::Connection(ConnectionEvent::Line(
                    "good".to_owned()
                )))
                .contains(&ShellAction::Print("ok".to_owned()))
        );
    }

    #[test]
    fn alias_consumes_input_before_the_engine() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"alias_literal("look", function() echo("alias") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Input("look".to_owned()));
        assert_eq!(actions, [ShellAction::Print("alias".to_owned())]);
    }

    #[test]
    fn send_bypasses_aliases() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"
                    trigger_literal("go", function() send("look") end)
                    alias_literal("look", function() echo("alias") end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "go".to_owned(),
        )));
        assert!(actions.contains(&ShellAction::SubmitInput("look".to_owned())));
        assert!(!actions.contains(&ShellAction::Print("alias".to_owned())));
    }

    #[test]
    fn timer_actions_are_appended_to_tick_actions() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source("test.luau", r#"after(10, function() echo("timer") end)"#)
            .unwrap();

        let actions = engine.apply(EngineEvent::Tick(10));
        assert!(actions.contains(&ShellAction::Print("timer".to_owned())));
    }

    #[test]
    fn send_gmcp_actions_are_mapped() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"trigger_literal("gmcp", function() send_gmcp("Char.Vitals {}") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "gmcp".to_owned(),
        )));
        assert!(actions.contains(&ShellAction::SendGmcp("Char.Vitals {}".to_owned())));
    }

    #[test]
    fn gmcp_ready_reaches_the_script_host() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "ready.luau",
                r#"gmcp.on_ready(function() echo("ready") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady));
        assert!(actions.contains(&ShellAction::Print("ready".to_owned())));
    }

    #[test]
    fn gmcp_subnegotiation_reaches_script_object_access() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "vitals.luau",
                r#"gmcp.receive("Char.Vitals", function(data) echo(tostring(data.hp)) end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Subnegotiation {
            option: halbarad_connection::telnet::TelnetOption::Gmcp,
            payload: b"Char.Vitals {\"hp\":10}".to_vec(),
        }));
        assert!(actions.contains(&ShellAction::Print("10".to_owned())));
    }

    #[test]
    fn gmcp_payload_is_split_into_module_and_payload() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"
                    trigger_literal("Char.Vitals", function()
                        echo("gmcp")
                    end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Subnegotiation {
            option: halbarad_connection::telnet::TelnetOption::Gmcp,
            payload: b"Char.Vitals {\"hp\":10}".to_vec(),
        }));

        assert!(actions.contains(&ShellAction::Print("gmcp".to_owned())));
    }
}
