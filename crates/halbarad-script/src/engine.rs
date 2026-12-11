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
    pub fn new(engine: E) -> anyhow::Result<Self> {
        Ok(Self {
            engine,
            host: ScriptHost::new()?,
        })
    }

    pub fn host(&self) -> &ScriptHost {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut ScriptHost {
        &mut self.host
    }

    pub fn engine(&self) -> &E {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut E {
        &mut self.engine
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
                // An alias callback cannot recursively expand aliases.
                return self.resolve_script_actions(actions, false);
            }
        }

        let script_event = self.script_event(&event);
        let script_actions = script_event
            .as_ref()
            .map(|event| self.host.on_event(event))
            .unwrap_or_default();

        let mut actions = self.engine.apply(event);
        actions.extend(self.resolve_script_actions(script_actions, true));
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
            Ok(()) => vec![ShellAction::Status(StatusEvent::Text(format!(
                "loaded {path}"
            )))],
            Err(error) => vec![ShellAction::Status(StatusEvent::Text(format!(
                "load failed: {error}"
            )))],
        })
    }

    fn resolve_script_actions(
        &mut self,
        actions: Vec<ScriptAction>,
        allow_inject: bool,
    ) -> Vec<ShellAction> {
        let mut resolved = Vec::with_capacity(actions.len());
        for action in actions {
            match action {
                ScriptAction::InjectInput(text) => {
                    if !allow_inject {
                        tracing::warn!(text = %text, "recursive inject ignored");
                        continue;
                    }
                    match self.host.on_input(&text) {
                        Some(actions) => {
                            resolved.extend(self.resolve_script_actions(actions, false))
                        }
                        None => resolved.push(ShellAction::SubmitInput(text)),
                    }
                }
                ScriptAction::Print(text) => resolved.push(ShellAction::Print(text)),
                ScriptAction::SendInput(text) => resolved.push(ShellAction::SubmitInput(text)),
                ScriptAction::SendGmcp(text) => resolved.push(ShellAction::SendGmcp(text)),
            }
        }
        resolved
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
    fn inject_runs_one_alias_pass() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"
                    trigger_literal("go", function() inject("look") end)
                    alias_literal("look", function() echo("alias") end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "go".to_owned(),
        )));
        assert!(actions.contains(&ShellAction::Print("alias".to_owned())));
        assert!(!actions.contains(&ShellAction::SubmitInput("look".to_owned())));
    }

    #[test]
    fn inject_without_alias_submits_input() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"trigger_literal("go", function() inject("north") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "go".to_owned(),
        )));
        assert!(actions.contains(&ShellAction::SubmitInput("north".to_owned())));
    }

    #[test]
    fn alias_cannot_recursively_inject() {
        let mut engine = ScriptedEngine::new(SessionEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"
                    alias_literal("go", function() inject("look") end)
                    alias_literal("look", function() echo("nested") end)
                "#,
            )
            .unwrap();

        assert!(engine.apply(EngineEvent::Input("go".to_owned())).is_empty());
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
