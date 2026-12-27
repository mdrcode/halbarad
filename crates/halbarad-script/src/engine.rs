use std::path::{Path, PathBuf};

use crate::host::default_gmcp_baseline_specs;
use crate::host::{GlobalSnapshot, HostScriptChange, ScriptHost, ScriptSummary};
use crate::line::{LineOutcome, StyledLine};
use crate::{ScriptAction, ScriptEvent};
use halbarad_engine::{Engine, EngineAction, EngineEvent};
use halbarad_protocol::ProtocolEvent;

/// Result of loading or reloading a script.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScriptLoadOutcome {
    /// Whether the script was actually loaded.
    pub loaded: bool,
    /// Actions emitted directly while executing the script.
    pub actions: Vec<EngineAction>,
    /// Actions emitted by callbacks invoked immediately during load, such as
    /// `connection.on_connect` while already connected.
    pub callback_actions: Vec<EngineAction>,
    /// Single-line banner declared by the script, if any.
    pub banner: Option<String>,
}

/// One script-set change applied atomically with its sibling changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptChange {
    pub old_path: Option<PathBuf>,
    pub new_path: Option<PathBuf>,
}

/// Outcome for one new or changed script in a batch.
#[derive(Debug, PartialEq, Eq)]
pub struct AppliedScript {
    pub path: PathBuf,
    pub outcome: ScriptLoadOutcome,
}

/// Outcome of a transactional script-set change.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScriptChangeOutcome {
    /// New/changed scripts in change order.
    pub scripts: Vec<AppliedScript>,
    /// Actions emitted after the batch commits, such as GMCP supports updates.
    pub trailing_actions: Vec<EngineAction>,
}

/// Engine decorator that gives a `ScriptHost` every engine event.
pub struct ScriptedEngine<E> {
    engine: E,
    host: ScriptHost,
}

impl<E> ScriptedEngine<E> {
    /// Load a config-provided script if it is not already loaded.
    pub fn load_script(&mut self, path: impl AsRef<Path>) -> Result<ScriptLoadOutcome, String> {
        self.load_script_inner(path.as_ref(), false, false)
    }

    /// Load a script and separate immediate callback actions from load actions.
    pub fn load_script_split(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<ScriptLoadOutcome, String> {
        self.load_script_inner(path.as_ref(), true, false)
    }

    /// Load a script file, erroring if its canonical path is already loaded.
    pub fn load_script_strict(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<ScriptLoadOutcome, String> {
        self.load_script_inner(path.as_ref(), false, true)
    }

    /// Reload a loaded script.
    pub fn reload_script(&mut self, path: impl AsRef<Path>) -> Result<ScriptLoadOutcome, String> {
        let path = path.as_ref();
        match self.host.reload(path) {
            Ok(banner) => Ok(self.finish_script_load(banner.as_deref(), false)),
            Err(error) => Err(format!("{error:#}")),
        }
    }

    /// Replace a loaded script path with a new source path, preserving load position.
    pub fn replace_script(
        &mut self,
        old_path: impl AsRef<Path>,
        new_path: impl AsRef<Path>,
    ) -> Result<ScriptLoadOutcome, String> {
        match self.host.replace(old_path, new_path) {
            Ok(banner) => Ok(self.finish_script_load(banner.as_deref(), false)),
            Err(error) => Err(format!("{error:#}")),
        }
    }

    /// Atomically apply a group of script additions, replacements, reloads,
    /// and removals. Failure leaves the previous loaded set intact.
    pub fn apply_script_changes(
        &mut self,
        changes: &[ScriptChange],
        capture_callback_actions: bool,
    ) -> Result<ScriptChangeOutcome, String> {
        let host_changes = changes
            .iter()
            .map(|change| HostScriptChange {
                old: change.old_path.clone(),
                new: change.new_path.clone(),
            })
            .collect::<Vec<_>>();
        self.host
            .apply_script_changes(&host_changes, capture_callback_actions)
            .map(|outcome| ScriptChangeOutcome {
                scripts: outcome
                    .scripts
                    .into_iter()
                    .map(|script| AppliedScript {
                        path: script.path,
                        outcome: ScriptLoadOutcome {
                            loaded: true,
                            actions: script.actions.into_iter().map(map_action).collect(),
                            callback_actions: script
                                .callback_actions
                                .into_iter()
                                .map(map_action)
                                .collect(),
                            banner: script.banner,
                        },
                    })
                    .collect(),
                trailing_actions: outcome
                    .trailing_actions
                    .into_iter()
                    .map(map_action)
                    .collect(),
            })
            .map_err(|error| format!("{error:#}"))
    }

    fn load_script_inner(
        &mut self,
        path: &Path,
        capture_callback_actions: bool,
        strict: bool,
    ) -> Result<ScriptLoadOutcome, String> {
        let capture = capture_callback_actions.then(|| self.host.capture_callback_actions());
        let result = if strict {
            self.host.load(path).map(Some)
        } else {
            match self.host.load_if_needed(path) {
                Ok(true) => Ok(Some(self.host.banner_for(path))),
                Ok(false) => Ok(None),
                Err(error) => Err(error),
            }
        };
        drop(capture);
        match result {
            Ok(Some(banner)) => {
                Ok(self.finish_script_load(banner.as_deref(), capture_callback_actions))
            }
            Ok(None) => Ok(ScriptLoadOutcome::default()),
            Err(error) => Err(format!("{error:#}")),
        }
    }

    fn finish_script_load(
        &mut self,
        banner: Option<&str>,
        capture_callback_actions: bool,
    ) -> ScriptLoadOutcome {
        let actions = self.take_script_actions();
        let callback_actions = if capture_callback_actions {
            self.take_callback_actions()
        } else {
            Vec::new()
        };
        ScriptLoadOutcome {
            loaded: true,
            actions,
            callback_actions,
            banner: banner.map(str::to_owned),
        }
    }

    pub fn new(engine: E) -> anyhow::Result<Self> {
        Ok(Self {
            engine,
            host: ScriptHost::new(0)?,
        })
    }

    /// Loaded scripts, sorted by canonical path.
    pub fn scripts(&self) -> Vec<ScriptSummary> {
        self.host.scripts()
    }

    /// Loaded canonical paths in original load order.
    pub fn loaded_script_paths_in_order(&self) -> Vec<PathBuf> {
        self.host.loaded_paths_in_order()
    }

    /// Script-defined global names, excluding standard and host API globals.
    pub fn script_global_names(&self) -> Vec<String> {
        self.host.script_global_names()
    }

    /// JSON encoding of a global's current value; `None` when absent or nil.
    pub fn global_json(&self, name: &str) -> Result<Option<GlobalSnapshot>, String> {
        self.host.global_json(name)
    }

    /// Clear a script global by setting it to nil. Returns false when absent.
    pub fn clear_global(&self, name: &str) -> Result<bool, String> {
        self.host.clear_global(name)
    }

    /// Replace the host-owned GMCP baseline modules advertised by the handshake.
    pub fn set_gmcp_baseline(&mut self, modules: Option<&[String]>) {
        let specs = match modules {
            Some(modules) => modules.to_vec(),
            None => default_gmcp_baseline_specs(),
        };
        self.host.set_gmcp_baseline(&specs);
    }

    /// Effective baseline plus script-desired GMCP modules for the handshake.
    pub fn gmcp_modules(&self) -> Vec<String> {
        self.host.effective_gmcp_specs()
    }

    /// Replace the script VM while keeping the wrapped engine and connection state.
    /// Returns whether the replaced VM's connection had GMCP ready.
    pub fn reset_vm(&mut self) -> anyhow::Result<bool> {
        let now_ms = self.host.now_ms();
        let snapshot = self.host.gmcp_snapshot();
        let connected = self.host.connection_connected();
        let baseline = self.host.gmcp_baseline_specs();
        let mut host = ScriptHost::new(now_ms)?;
        host.set_gmcp_baseline(&baseline);
        host.seed_gmcp_cache(&snapshot.raw);
        host.set_connection_connected(connected);
        self.host = host;
        Ok(snapshot.ready)
    }

    /// Mark a replaced VM ready on a live connection and send one Supports.Set.
    pub fn activate_connected_gmcp(&mut self) -> Vec<EngineAction> {
        self.host
            .activate_connected_gmcp()
            .into_iter()
            .map(map_action)
            .collect()
    }

    /// Mark the current connection open and run connection.on_connect hooks.
    pub fn connection_connected(&mut self) -> Vec<EngineAction> {
        self.host
            .connect_connection()
            .into_iter()
            .map(map_action)
            .collect()
    }

    /// Reset connection-scoped state and run connection.on_disconnect hooks.
    pub fn connection_disconnected(&mut self) -> Vec<EngineAction>
    where
        E: Engine,
    {
        self.engine.reset_connection();
        self.host
            .disconnect_connection()
            .into_iter()
            .map(map_action)
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn host_mut(&mut self) -> &mut ScriptHost {
        &mut self.host
    }

    fn script_event(&self, event: &EngineEvent) -> Option<ScriptEvent> {
        match event {
            EngineEvent::Connection(event) => match event {
                ProtocolEvent::ServerPrompt(prompt) => {
                    Some(ScriptEvent::Prompt(prompt.text.clone()))
                }
                ProtocolEvent::Gmcp { module, raw, json } => Some(ScriptEvent::Gmcp {
                    module: module.clone(),
                    payload: raw.clone(),
                    json: json.clone(),
                }),
                ProtocolEvent::GmcpDisabled => Some(ScriptEvent::GmcpDisabled),
                _ => None,
            },
            // Aliases run before this conversion; input is never a trigger event.
            EngineEvent::Input(_) => None,
            EngineEvent::Tick(now) => Some(ScriptEvent::Tick(*now)),
            EngineEvent::SecretInput => None,
        }
    }
}

impl<E: Engine> Engine for ScriptedEngine<E> {
    fn shell_vars(&self, names: &[String]) -> std::collections::BTreeMap<String, String> {
        self.host.shell_vars(names)
    }

    fn reset_connection(&mut self) {
        self.engine.reset_connection();
        self.host.reset_connection();
    }

    fn apply(&mut self, event: EngineEvent) -> Vec<EngineAction> {
        if let EngineEvent::Input(line) = &event {
            if let Some(actions) = self.host.on_input(line) {
                return actions.into_iter().map(map_action).collect();
            }
        }

        if let EngineEvent::Connection(ProtocolEvent::ServerLine(line)) = &event {
            let styled = StyledLine::parse_ansi(&line.text, false);
            let (script_actions, mutation) = self.host.on_line(&styled.plain_text(), false);
            let mutated = mutation.apply(styled);
            let mut actions = self.engine.apply(event);
            apply_server_line_mutation(&mut actions, mutated);
            actions.extend(script_actions.into_iter().map(map_action));
            return actions;
        }

        if let EngineEvent::Connection(ProtocolEvent::GmcpReady { advertised_specs }) = &event {
            let script_actions = self.host.on_gmcp_ready(advertised_specs.clone());
            let mut actions = self.engine.apply(event);
            actions.extend(script_actions.into_iter().map(map_action));
            return actions;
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

fn apply_server_line_mutation(actions: &mut Vec<EngineAction>, mutated: LineOutcome) {
    if mutated == LineOutcome::Unchanged {
        return;
    }
    let Some(index) = actions
        .iter()
        .position(|action| matches!(action, EngineAction::ServerLine(_)))
    else {
        return;
    };
    match mutated {
        LineOutcome::Replace(text) => {
            if let EngineAction::ServerLine(line) = &mut actions[index] {
                line.text = text;
            }
        }
        LineOutcome::Gag => {
            actions.remove(index);
        }
        LineOutcome::Unchanged => {}
    }
}

impl<E> ScriptedEngine<E> {
    fn take_script_actions(&mut self) -> Vec<EngineAction> {
        self.host
            .take_actions()
            .into_iter()
            .map(map_action)
            .collect()
    }

    fn take_callback_actions(&mut self) -> Vec<EngineAction> {
        self.host
            .take_callback_actions()
            .into_iter()
            .map(map_action)
            .collect()
    }
}

fn map_action(action: ScriptAction) -> EngineAction {
    match action {
        ScriptAction::Print(text) => EngineAction::ScriptOutput(text),
        ScriptAction::SendInput(text) => EngineAction::SubmitInput(text),
        ScriptAction::SendGmcp(text) => EngineAction::SendGmcp(text),
        ScriptAction::Notify { title, body } => EngineAction::Notify { title, body },
        ScriptAction::Error(text) => EngineAction::Error(text),
        ScriptAction::ReplaceHints(hints) => EngineAction::ReplaceHints(hints),
        ScriptAction::SetCharacter(name) => EngineAction::SetCharacter(name),
        ScriptAction::ClearCharacter => EngineAction::ClearCharacter,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_engine::TelnetEngine;
    use halbarad_protocol::ServerLine;

    fn gmcp_ready() -> ProtocolEvent {
        ProtocolEvent::GmcpReady {
            advertised_specs: default_gmcp_baseline_specs(),
        }
    }

    fn server_line(text: impl Into<String>) -> ServerLine {
        ServerLine {
            text: text.into(),
            generation: 1,
        }
    }

    fn server_event(text: impl Into<String>) -> EngineEvent {
        EngineEvent::Connection(ProtocolEvent::ServerLine(server_line(text)))
    }

    #[test]
    fn script_completion_hints_are_appended_to_engine_actions() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "hints.luau",
                r#"
                    trigger_literal("go", function()
                        completions.replace_hints({
                            { text = "stonedoor", commands = { "o", "open" } },
                            { text = "Ithilien" },
                        })
                    end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(server_event("go"));
        assert!(actions.contains(&EngineAction::ReplaceHints(vec![
            halbarad_engine::CompletionHint {
                text: "stonedoor".to_owned(),
                commands: vec!["o".to_owned(), "open".to_owned()],
            },
            halbarad_engine::CompletionHint {
                text: "Ithilien".to_owned(),
                commands: Vec::new(),
            },
        ])));
    }

    #[test]
    fn script_context_actions_map_to_engine_actions() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "context.luau",
                r#"
                    trigger_literal("set", function() context.set_character("Helfric") end)
                    trigger_literal("clear", function() context.clear_character() end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(server_event("set"));
        assert!(actions.contains(&EngineAction::SetCharacter("Helfric".to_owned())));
        let actions = engine.apply(server_event("clear"));
        assert!(actions.contains(&EngineAction::ClearCharacter));
    }

    #[test]
    fn script_actions_are_appended_to_engine_actions() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"
                    trigger_literal("hello", function()
                        print("script")
                        send("look")
                        notify("title", "body")
                    end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(server_event("hello"));

        assert!(actions.contains(&EngineAction::ScriptOutput("script".to_owned())));
        assert!(actions.contains(&EngineAction::SubmitInput("look".to_owned())));
        assert!(actions.contains(&EngineAction::Notify {
            title: Some("title".to_owned()),
            body: "body".to_owned(),
        }));
    }

    #[test]
    fn load_and_reload_outcomes_include_script_banners() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"script_banner(" first "); script_banner("second")"#,
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let outcome = engine.load_script(&path).unwrap();
        assert!(outcome.loaded);
        assert_eq!(outcome.banner.as_deref(), Some("second"));

        std::fs::write(&path, r#"script_banner("third")"#).unwrap();
        let outcome = engine.reload_script(&path).unwrap();
        assert_eq!(outcome.banner.as_deref(), Some("third"));

        std::fs::write(&path, r#"script_banner("   ")"#).unwrap();
        let outcome = engine.reload_script(&path).unwrap();
        assert_eq!(outcome.banner, None);
    }

    #[test]
    fn script_banner_rejects_multiline_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(&path, r#"script_banner("first\nsecond")"#).unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let error = engine.load_script_strict(&path).unwrap_err();
        assert!(error.contains("single line"), "unexpected error: {error}");
    }

    #[test]
    fn reconnect_keeps_host_state_and_new_engine_is_fresh() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "state.luau",
                r#"
                    counter = (counter or 0)
                    trigger_literal("go", function()
                        counter = counter + 1
                        print(tostring(counter))
                    end)
                "#,
            )
            .unwrap();

        let line = || server_event("go");
        assert!(
            engine
                .apply(line())
                .contains(&EngineAction::ScriptOutput("1".to_owned()))
        );
        engine.apply(EngineEvent::Connection(ProtocolEvent::GmcpDisabled));
        engine.apply(EngineEvent::Connection(gmcp_ready()));
        assert!(
            engine
                .apply(line())
                .contains(&EngineAction::ScriptOutput("2".to_owned()))
        );

        let mut fresh = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let actions = fresh.apply(line());
        assert!(!actions.contains(&EngineAction::ScriptOutput("1".to_owned())));
        assert!(!actions.contains(&EngineAction::ScriptOutput("2".to_owned())));
    }

    #[test]
    fn shell_vars_forwards_to_script_globals() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source("vars.luau", r#"char_status = "poisoned""#)
            .unwrap();

        let vars = engine.shell_vars(&["char_status".to_owned(), "missing".to_owned()]);
        assert_eq!(vars.get("char_status"), Some(&"poisoned".to_owned()));
        assert!(!vars.contains_key("missing"));
    }

    #[test]
    fn secret_input_does_not_reach_script_triggers() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "secret.luau",
                r#"trigger_literal("hunter2", function() print("leak") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::SecretInput);
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, EngineAction::ScriptOutput(text) if text == "leak"))
        );
    }

    #[test]
    fn gmcp_registration_waits_for_ready_then_syncs_full_supports() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gmcp.luau");
        std::fs::write(
            &path,
            r#"gmcp.on_ready(function() gmcp.register("Group") end)"#,
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let outcome = engine.load_script(&path).unwrap();
        assert!(
            !outcome
                .actions
                .iter()
                .any(|action| matches!(action, EngineAction::SendGmcp(_)))
        );

        let actions = engine.apply(EngineEvent::Connection(gmcp_ready()));
        assert!(actions.contains(&EngineAction::SendGmcp(
            "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
        )));
    }

    #[test]
    fn gmcp_ready_corrects_modules_registered_before_queued_ready() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "late-gmcp.luau",
                r#"trigger_literal("go", function() gmcp.register("Group") end)"#,
            )
            .unwrap();
        engine.apply(server_event("go"));

        let actions = engine.apply(EngineEvent::Connection(ProtocolEvent::GmcpReady {
            advertised_specs: vec![
                "Core 1".to_owned(),
                "Char 1".to_owned(),
                "Room 1".to_owned(),
            ],
        }));
        assert!(actions.contains(&EngineAction::SendGmcp(
            "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
        )));
    }

    #[test]
    fn failed_load_preserves_existing_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good.luau");
        let bad = dir.path().join("bad.luau");
        std::fs::write(
            &good,
            r#"trigger_literal("good", function() print("ok") end)"#,
        )
        .unwrap();
        std::fs::write(&bad, r#"trigger_literal("bad", function() end"#).unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine.load_script_strict(&good).unwrap();
        assert!(engine.load_script_strict(&bad).is_err());

        assert!(
            engine
                .apply(server_event("good"))
                .contains(&EngineAction::ScriptOutput("ok".to_owned()))
        );
    }

    #[test]
    fn alias_consumes_input_before_the_engine() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"alias_literal("look", function() print("alias") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Input("look".to_owned()));
        assert_eq!(actions, [EngineAction::ScriptOutput("alias".to_owned())]);
    }

    #[test]
    fn send_bypasses_aliases() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"
                    trigger_literal("go", function() send("look") end)
                    alias_literal("look", function() print("alias") end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(server_event("go"));
        assert!(actions.contains(&EngineAction::SubmitInput("look".to_owned())));
        assert!(!actions.contains(&EngineAction::ScriptOutput("alias".to_owned())));
    }

    #[test]
    fn timer_actions_are_appended_to_tick_actions() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source("test.luau", r#"after(10, function() print("timer") end)"#)
            .unwrap();

        let actions = engine.apply(EngineEvent::Tick(10));
        assert!(actions.contains(&EngineAction::ScriptOutput("timer".to_owned())));
    }

    #[test]
    fn send_gmcp_actions_are_mapped() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"trigger_literal("gmcp", function() send_gmcp("Char.Vitals {}") end)"#,
            )
            .unwrap();

        let actions = engine.apply(server_event("gmcp"));
        assert!(actions.contains(&EngineAction::SendGmcp("Char.Vitals {}".to_owned())));
    }

    #[test]
    fn gmcp_modules_include_script_desires_and_custom_baseline() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine.set_gmcp_baseline(Some(&["Core 1".to_owned(), "Room 1".to_owned()]));
        engine
            .host_mut()
            .load_source("gmcp.luau", r#"gmcp.register("Group")"#)
            .unwrap();

        assert_eq!(
            engine.gmcp_modules(),
            vec![
                "Core 1".to_owned(),
                "Room 1".to_owned(),
                "Group 1".to_owned()
            ]
        );
    }

    #[test]
    fn timers_continue_while_gmcp_is_unready() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "timer.luau",
                r#"
                    after(10, function()
                        print(tostring(gmcp.is_ready()) .. ":timer")
                    end)
                "#,
            )
            .unwrap();
        engine.apply(EngineEvent::Connection(gmcp_ready()));
        engine.apply(EngineEvent::Connection(ProtocolEvent::GmcpDisabled));

        let actions = engine.apply(EngineEvent::Tick(10));
        assert!(actions.contains(&EngineAction::ScriptOutput("false:timer".to_owned())));
    }

    #[test]
    fn reset_vm_clears_scripts_and_advertises_baseline_supports() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "gmcp.luau",
                r#"
                    gmcp.register("Group")
                    trigger_literal("go", function() print("kept") end)
                "#,
            )
            .unwrap();
        engine.apply(EngineEvent::Connection(gmcp_ready()));
        engine.apply(EngineEvent::Connection(
            ProtocolEvent::gmcp(b"Char.Vitals {\"hp\":10}").unwrap(),
        ));

        assert!(engine.reset_vm().unwrap());
        let actions = engine.activate_connected_gmcp();
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::SendGmcp(text)
                if text == "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\"]"
        )));
        assert!(
            !engine
                .apply(server_event("go"))
                .contains(&EngineAction::ScriptOutput("kept".to_owned()))
        );
        engine
            .host_mut()
            .load_source(
                "check.luau",
                r#"trigger_literal("check", function()
                    print(tostring(gmcp.is_ready()) .. ":" .. tostring(gmcp.Char.Vitals.hp))
                end)"#,
            )
            .unwrap();
        assert!(
            engine
                .apply(server_event("check"))
                .contains(&EngineAction::ScriptOutput("true:10".to_owned()))
        );
    }

    #[test]
    fn reset_vm_preserves_connection_state_and_runs_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.luau");
        std::fs::write(
            &path,
            r#"
                connection.on_connect(function() print("late connect") end)
                connection.on_disconnect(function() print("disconnect hook") end)
            "#,
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let _ = engine.connection_connected();
        assert!(!engine.reset_vm().unwrap());
        let outcome = engine.load_script(&path).unwrap();
        assert!(
            outcome
                .actions
                .contains(&EngineAction::ScriptOutput("late connect".to_owned()))
        );
        let actions = engine.connection_disconnected();
        assert!(actions.contains(&EngineAction::ScriptOutput("disconnect hook".to_owned())));
        assert!(engine.connection_disconnected().is_empty());
    }

    #[test]
    fn gmcp_ready_reaches_the_script_host() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "ready.luau",
                r#"gmcp.on_ready(function() print("ready") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(gmcp_ready()));
        assert!(actions.contains(&EngineAction::ScriptOutput("ready".to_owned())));
    }

    #[test]
    fn gmcp_subnegotiation_reaches_script_object_access() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "vitals.luau",
                r#"gmcp.receive("Char.Vitals", function(data) print(tostring(data.hp)) end)"#,
            )
            .unwrap();
        engine.apply(EngineEvent::Connection(gmcp_ready()));

        let actions = engine.apply(EngineEvent::Connection(
            ProtocolEvent::gmcp(b"Char.Vitals {\"hp\":10}").unwrap(),
        ));
        assert!(actions.contains(&EngineAction::ScriptOutput("10".to_owned())));
    }

    #[test]
    fn reset_connection_keeps_script_registrations() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "state.luau",
                r#"trigger_literal("go", function() print("kept") end)"#,
            )
            .unwrap();
        engine.apply(EngineEvent::Connection(gmcp_ready()));

        engine.reset_connection();

        let actions = engine.apply(server_event("go"));
        assert!(actions.contains(&EngineAction::ScriptOutput("kept".to_owned())));
    }

    #[test]
    fn gmcp_payload_is_split_into_module_and_payload() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"
                    trigger_literal("Char.Vitals", function()
                        print("gmcp")
                    end)
                "#,
            )
            .unwrap();
        engine.apply(EngineEvent::Connection(gmcp_ready()));

        let actions = engine.apply(EngineEvent::Connection(
            ProtocolEvent::gmcp(b"Char.Vitals {\"hp\":10}").unwrap(),
        ));

        assert!(actions.contains(&EngineAction::ScriptOutput("gmcp".to_owned())));
    }

    #[test]
    fn trigger_can_rewrite_a_server_line() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "rewrite.luau",
                r#"trigger_literal("hello", function(_, _, out) out:replace("goodbye") end)"#,
            )
            .unwrap();

        let actions = engine.apply(server_event("hello"));
        assert!(actions.contains(&EngineAction::ServerLine(server_line("goodbye"))));
        assert!(!actions.contains(&EngineAction::ServerLine(server_line("hello"))));
    }

    #[test]
    fn trigger_can_gag_a_server_line() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "gag.luau",
                r#"trigger_literal("hidden", function(_, _, out) out:gag() end)"#,
            )
            .unwrap();

        let actions = engine.apply(server_event("hidden"));
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, EngineAction::ServerLine(_)))
        );
    }

    #[test]
    fn trigger_can_append_and_style_a_server_line() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "decorate.luau",
                r##"
                    trigger_literal("hello", function(_, _, out)
                        out:style({ fg = "#ff0000" })
                        out:append("!")
                    end)
                "##,
            )
            .unwrap();

        let actions = engine.apply(server_event("hello"));
        assert!(actions.contains(&EngineAction::ServerLine(server_line(
            "\x1b[38;2;255;0;0mhello!\x1b[0m"
        ))));
    }

    #[test]
    fn trigger_can_style_the_matched_span() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "highlight.luau",
                r#"trigger_literal("two", function(_, _, out) out:style_match({ bold = true }) end)"#,
            )
            .unwrap();

        let actions = engine.apply(server_event("one two"));
        assert!(actions.contains(&EngineAction::ServerLine(server_line(
            "one \x1b[1mtwo\x1b[0m"
        ))));
    }

    #[test]
    fn prompt_mutations_are_rejected() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "prompt.luau",
                r#"
                    trigger_literal("prompt", function(_, _, out)
                        if out:is_prompt() and not out:gag() then
                            print("prompt mutation rejected")
                        end
                    end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ProtocolEvent::ServerPrompt(
            halbarad_protocol::ServerPrompt {
                text: "prompt".to_owned(),
                generation: 1,
            },
        )));
        assert!(actions.contains(&EngineAction::ScriptOutput(
            "prompt mutation rejected".to_owned()
        )));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::ServerPrompt(prompt) if prompt.text == "prompt"
        )));
    }
}
