use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::boxed_error;
use crate::host::default_gmcp_baseline_specs;
use crate::host::{GlobalSnapshot, ScriptHost, ScriptSummary};
use crate::line::{LineOutcome, StyledLine};
use crate::outcome::ScriptLoadOutcome;
use crate::packages::operations;
use crate::packages::{
    PackageApplyResult, PackageLoadState, PackageLoadStates, PackageOperation, PackageOutcome,
    PackagePreparationInput, PreparedPackageOperation, PreparedPackageRollback, lifecycle_notice,
    script_identity,
};
use crate::script_lifecycle::{
    PreparedScriptOperation, PreparedScriptPlan, ScriptOperation, ScriptPreparationInput,
};
use crate::{ScriptAction, ScriptEvent};
use halbarad_engine::{Engine, EngineAction, EngineEvent};
use halbarad_package::{GitBackend, PackageManager};
use halbarad_protocol::ProtocolEvent;

mod config_load;

pub use self::config_load::{
    ConfigLoadEffect, ConfigLoadOrigin, ConfigLoadOutcome, ConfigPreparationInput,
    PreparedConfigLoad,
};

/// Engine decorator that owns the script VM/host and package state.
pub struct ScriptedEngine<E> {
    engine: E,
    host: ScriptHost,
    package_manager: Option<PackageManager>,
    package_states: PackageLoadStates,
}

impl<E> ScriptedEngine<E> {
    /// Load a config-provided script if it is not already loaded.
    pub fn load_script(&mut self, path: impl AsRef<Path>) -> crate::Result<ScriptLoadOutcome> {
        self.load_script_inner(path.as_ref(), false)
    }

    /// Load a script file, erroring if its canonical path is already loaded.
    pub fn load_script_strict(
        &mut self,
        path: impl AsRef<Path>,
    ) -> crate::Result<ScriptLoadOutcome> {
        self.load_script_inner(path.as_ref(), true)
    }

    /// Reload a loaded script.
    pub fn reload_script(&mut self, path: impl AsRef<Path>) -> crate::Result<ScriptLoadOutcome> {
        let path = path.as_ref();
        let capture = self.host.capture_callback_actions();
        let result = self.host.reload(path);
        drop(capture);
        match result {
            Ok(banner) => Ok(self.finish_script_load(banner.as_deref())),
            Err(error) => Err(boxed_error(format!("{error:#}"))),
        }
    }

    fn load_prepared_script(
        &mut self,
        canonical: PathBuf,
        source: String,
        strict: bool,
    ) -> crate::Result<ScriptLoadOutcome> {
        let capture = self.host.capture_callback_actions();
        let result = if strict {
            self.host.load_prepared(canonical, source).map(Some)
        } else if self.host.has_loaded_path(&canonical) {
            Ok(None)
        } else {
            self.host.load_prepared(canonical, source).map(Some)
        };
        drop(capture);
        match result {
            Ok(Some(banner)) => Ok(self.finish_script_load(banner.as_deref())),
            Ok(None) => Ok(ScriptLoadOutcome::default()),
            Err(error) => Err(boxed_error(format!("{error:#}"))),
        }
    }

    pub(crate) fn load_prepared_script_if_needed(
        &mut self,
        canonical: PathBuf,
        source: String,
    ) -> crate::Result<ScriptLoadOutcome> {
        self.load_prepared_script(canonical, source, false)
    }

    fn reload_prepared_script(
        &mut self,
        canonical: PathBuf,
        source: String,
    ) -> crate::Result<ScriptLoadOutcome> {
        let capture = self.host.capture_callback_actions();
        let result = self.host.reload_prepared(canonical, source);
        drop(capture);
        match result {
            Ok(banner) => Ok(self.finish_script_load(banner.as_deref())),
            Err(error) => Err(boxed_error(format!("{error:#}"))),
        }
    }

    fn load_script_inner(&mut self, path: &Path, strict: bool) -> crate::Result<ScriptLoadOutcome> {
        let capture = self.host.capture_callback_actions();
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
            Ok(Some(banner)) => Ok(self.finish_script_load(banner.as_deref())),
            Ok(None) => Ok(ScriptLoadOutcome::default()),
            Err(error) => Err(boxed_error(format!("{error:#}"))),
        }
    }

    fn finish_script_load(&mut self, banner: Option<&str>) -> ScriptLoadOutcome {
        let actions = self.take_script_actions();
        let callback_actions = self.take_callback_actions();
        ScriptLoadOutcome {
            loaded: true,
            actions,
            callback_actions,
            banner: banner.map(str::to_owned),
        }
    }

    pub fn new(engine: E) -> crate::Result<Self> {
        Ok(Self {
            engine,
            host: ScriptHost::new(0).map_err(|error| boxed_error(error.to_string()))?,
            package_manager: None,
            package_states: PackageLoadStates::default(),
        })
    }

    /// Configure package storage inside this script VM facade.
    pub fn open_package_runtime(
        &mut self,
        home: impl Into<PathBuf>,
        git: Arc<dyn GitBackend>,
    ) -> crate::Result<()> {
        let manager = PackageManager::open(home, git)?;
        self.package_manager = Some(manager);
        self.package_states = PackageLoadStates::default();
        Ok(())
    }

    pub fn package_state(&self, alias: &str) -> PackageLoadState<'_> {
        self.package_states.state(alias)
    }

    pub fn package_is_loaded(&self, alias: &str) -> bool {
        self.package_states.is_loaded(alias)
    }

    pub fn package_is_configured(&self) -> bool {
        self.package_manager.is_some()
    }

    /// Owned input for background config script/package file preparation.
    pub fn config_preparation_input(&self) -> ConfigPreparationInput {
        ConfigPreparationInput::new(self.package_manager.clone())
    }

    pub fn script_identity(&self, path: &Path) -> String {
        script_identity(path, &self.package_states)
    }

    pub fn package_for_script(&self, path: &Path) -> Option<&str> {
        self.package_states
            .owner_for_path(path)
            .map(|(alias, _)| alias)
    }

    /// Owned input for a background `/scripts load` or `/scripts reload`.
    pub fn script_preparation_input(&self, operation: ScriptOperation) -> ScriptPreparationInput {
        ScriptPreparationInput::new(
            operation,
            self.package_states.owned_paths(),
            self.host.loaded_paths_in_order().into_iter().collect(),
        )
    }

    /// Apply prepared script lifecycle work on the event loop.
    pub fn apply_script_preparation(
        &mut self,
        prepared: PreparedScriptOperation,
    ) -> Vec<EngineAction> {
        match prepared.into_plan() {
            PreparedScriptPlan::PackageManaged { identity, alias } => {
                vec![EngineAction::Warning(format!(
                    "package-managed script: {identity}; use /packages reload {alias}"
                ))]
            }
            PreparedScriptPlan::Error {
                verb,
                path,
                message,
            } => {
                tracing::error!(path = %path, error = %message, "{verb} failed");
                vec![EngineAction::Error(format!("{verb} failed: {message}"))]
            }
            PreparedScriptPlan::Load {
                input_path,
                canonical,
                source,
            } => match self.load_prepared_script(canonical, source, true) {
                Ok(outcome) => script_load_actions(outcome, "Loaded", &input_path),
                Err(error) => {
                    tracing::error!(path = %input_path, %error, "script load failed");
                    vec![EngineAction::Error(format!("load failed: {error}"))]
                }
            },
            PreparedScriptPlan::Reload {
                input_path,
                canonical,
                source,
            } => match self.reload_prepared_script(canonical, source) {
                Ok(outcome) => script_load_actions(outcome, "Reloaded", &input_path),
                Err(error) => {
                    tracing::error!(path = %input_path, %error, "script reload failed");
                    vec![EngineAction::Error(format!("reload failed: {error}"))]
                }
            },
        }
    }

    /// Owned input for a background package preparation.
    pub fn package_preparation_input(
        &self,
        operation: PackageOperation,
    ) -> PackagePreparationInput {
        operations::preparation_input(
            operation,
            self.package_manager.clone(),
            &self.host,
            &self.package_states,
        )
    }

    /// Apply a prepared package operation on the event loop.
    pub fn apply_package_preparation(
        &mut self,
        prepared: PreparedPackageOperation,
    ) -> PackageApplyResult {
        operations::apply(
            prepared.into_inner(),
            &mut self.package_manager,
            &mut self.host,
            &mut self.package_states,
        )
    }

    /// Apply a prepared package storage rollback on the event loop.
    pub fn apply_package_rollback(
        &mut self,
        prepared: PreparedPackageRollback,
    ) -> Vec<PackageOutcome> {
        operations::apply_rollback(prepared.into_inner(), &mut self.package_manager)
    }

    #[cfg(test)]
    pub(crate) fn package_manager(&self) -> Option<&PackageManager> {
        self.package_manager.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn package_manager_mut(&mut self) -> Option<&mut PackageManager> {
        self.package_manager.as_mut()
    }

    #[cfg(test)]
    pub(crate) fn package_states(&self) -> &PackageLoadStates {
        &self.package_states
    }

    /// Loaded scripts, sorted by canonical path.
    pub fn scripts(&self) -> Vec<ScriptSummary> {
        self.host.scripts()
    }

    /// Loaded canonical paths in current registration order.
    pub fn loaded_script_paths_in_order(&self) -> Vec<PathBuf> {
        self.host.loaded_paths_in_order()
    }

    /// Script-defined global names, excluding standard and host API globals.
    pub fn script_global_names(&self) -> Vec<String> {
        self.host.script_global_names()
    }

    /// JSON encoding of a global's current value; `None` when absent or nil.
    pub fn global_json(&self, name: &str) -> crate::Result<Option<GlobalSnapshot>> {
        self.host.global_json(name).map_err(boxed_error)
    }

    /// Clear a script global by setting it to nil. Returns false when absent.
    pub fn clear_global(&self, name: &str) -> crate::Result<bool> {
        self.host.clear_global(name).map_err(boxed_error)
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
    pub fn reset_vm(&mut self) -> crate::Result<bool> {
        let now_ms = self.host.now_ms();
        let snapshot = self.host.gmcp_snapshot();
        let connected = self.host.connection_connected();
        let baseline = self.host.gmcp_baseline_specs();
        let mut host = ScriptHost::new(now_ms).map_err(|error| boxed_error(error.to_string()))?;
        host.set_gmcp_baseline(&baseline);
        host.seed_gmcp_cache(&snapshot.raw);
        host.set_connection_connected(connected);
        self.host = host;
        self.package_states.clear_all();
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

fn script_load_actions(outcome: ScriptLoadOutcome, verb: &str, path: &str) -> Vec<EngineAction> {
    let mut actions = outcome.actions;
    actions.push(lifecycle_notice(verb, path, outcome.banner.as_deref()));
    actions.extend(outcome.callback_actions);
    actions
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
        if let EngineEvent::Input(line) = &event
            && let Some(actions) = self.host.on_input(line)
        {
            return actions.into_iter().map(map_action).collect();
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

pub(crate) fn map_action(action: ScriptAction) -> EngineAction {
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
        assert!(
            error.to_string().contains("single line"),
            "unexpected error: {error}"
        );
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
                .callback_actions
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
