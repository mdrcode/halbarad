use halbarad_connection::ConnectionEvent;
use halbarad_engine::{EngineEvent, MudEngine, ShellAction, StatusEvent};

use crate::{OutputId, ScriptAction, ScriptEvent, ScriptHost};

/// Engine decorator that gives a `ScriptHost` every engine event.
pub struct ScriptedEngine<E> {
    engine: E,
    host: ScriptHost,
    next_output_id: u64,
}

impl<E> ScriptedEngine<E> {
    pub fn new(engine: E) -> anyhow::Result<Self> {
        Ok(Self {
            engine,
            host: ScriptHost::new()?,
            next_output_id: 0,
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

    fn next_output_id(&mut self) -> OutputId {
        self.next_output_id = self.next_output_id.saturating_add(1);
        OutputId(self.next_output_id)
    }

    fn script_event(&mut self, event: &EngineEvent) -> Option<ScriptEvent> {
        match event {
            EngineEvent::Connection(event) => match event {
                ConnectionEvent::Line(text) => {
                    let id = self.next_output_id();
                    Some(ScriptEvent::Line {
                        id,
                        raw: text.clone(),
                        plain: text.clone(),
                    })
                }
                ConnectionEvent::ServerLine(line) => {
                    let id = self.next_output_id();
                    Some(ScriptEvent::Line {
                        id,
                        raw: line.text.clone(),
                        plain: line.text.clone(),
                    })
                }
                ConnectionEvent::ServerPrompt(prompt) => {
                    let id = self.next_output_id();
                    Some(ScriptEvent::Prompt {
                        id,
                        raw: prompt.text.clone(),
                        plain: prompt.text.clone(),
                    })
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
                return actions.into_iter().filter_map(map_action).collect();
            }
        }

        let script_event = self.script_event(&event);
        let script_actions = script_event
            .as_ref()
            .map(|event| self.host.on_event(event))
            .unwrap_or_default();

        let mut actions = self.engine.apply(event);
        actions.extend(script_actions.into_iter().filter_map(map_action));
        actions
    }
}

impl<E> ScriptedEngine<E> {
    fn script_command(&mut self, line: &str) -> Option<Vec<ShellAction>> {
        let rest = line.strip_prefix("/load")?;
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let path = rest.trim();
        if path.is_empty() {
            return Some(vec![ShellAction::Status(StatusEvent::Text(
                "usage: /load <path>".to_owned(),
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
}

fn map_action(action: ScriptAction) -> Option<ShellAction> {
    match action {
        ScriptAction::Print(text) => Some(ShellAction::Print(text)),
        ScriptAction::SendInput(text) | ScriptAction::InjectInput(text) => {
            Some(ShellAction::SubmitInput(text))
        }
        ScriptAction::SendGmcp(text) => Some(ShellAction::SendGmcp(text)),
        ScriptAction::Error(message) => Some(ShellAction::Status(StatusEvent::Text(message))),
        // Output rewriting needs an engine-output identity that does not exist yet.
        ScriptAction::Suppress(_) | ScriptAction::Replace { .. } => None,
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
