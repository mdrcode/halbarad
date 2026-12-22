use std::path::{Path, PathBuf};

use crate::host::default_gmcp_baseline_specs;
use crate::line::{LineOutcome, StyledLine};
use crate::{ScriptAction, ScriptEvent, ScriptHost};
use halbarad_command::{Command, CommandOwner};
use halbarad_connection::ConnectionEvent;
use halbarad_engine::{Engine, EngineAction, EngineEvent};

const GLOBALS_SHOW_MAX_LINES: usize = 20;

/// Engine actions returned by loading a script.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScriptLoadActions {
    /// Actions emitted directly while executing the script.
    pub actions: Vec<EngineAction>,
    /// Actions emitted by callbacks invoked immediately during load, such as
    /// `connection.on_connect` while already connected.
    pub callback_actions: Vec<EngineAction>,
}

/// Engine decorator that gives a `ScriptHost` every engine event.
pub struct ScriptedEngine<E> {
    engine: E,
    host: ScriptHost,
    display_root: Option<PathBuf>,
    gmcp_baseline_specs: Vec<String>,
}

impl<E> ScriptedEngine<E> {
    /// Load a config-provided script if it is not already loaded.
    pub fn load_script(&mut self, path: impl AsRef<Path>) -> Result<Vec<EngineAction>, String> {
        self.load_script_inner(path.as_ref(), false)
            .map(|loaded| loaded.actions)
    }

    /// Load a script and separate immediate callback actions from load actions.
    pub fn load_script_split(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<ScriptLoadActions, String> {
        self.load_script_inner(path.as_ref(), true)
    }

    /// Whether a script path is currently loaded.
    pub fn is_script_loaded(&self, path: impl AsRef<std::path::Path>) -> bool {
        self.host.is_loaded(path)
    }

    /// Reload a loaded config-provided script.
    pub fn reload_script(&mut self, path: impl AsRef<Path>) -> Result<Vec<EngineAction>, String> {
        self.reload_script_inner(path.as_ref(), false)
            .map(|loaded| loaded.actions)
    }

    /// Reload a script and separate immediate callback actions from load actions.
    pub fn reload_script_split(
        &mut self,
        path: impl AsRef<Path>,
    ) -> Result<ScriptLoadActions, String> {
        self.reload_script_inner(path.as_ref(), true)
    }

    fn load_script_inner(
        &mut self,
        path: &Path,
        capture_callback_actions: bool,
    ) -> Result<ScriptLoadActions, String> {
        let capture = capture_callback_actions.then(|| self.host.capture_callback_actions());
        let result = self.host.load_if_needed(path);
        drop(capture);
        match result {
            Ok(true) => {
                let banner = self.host.banner_for(path);
                Ok(self.finish_script_load(
                    path,
                    "Loaded",
                    banner.as_deref(),
                    capture_callback_actions,
                ))
            }
            Ok(false) => Ok(ScriptLoadActions::default()),
            Err(error) => Err(format!("{error:#}")),
        }
    }

    fn reload_script_inner(
        &mut self,
        path: &Path,
        capture_callback_actions: bool,
    ) -> Result<ScriptLoadActions, String> {
        let capture = capture_callback_actions.then(|| self.host.capture_callback_actions());
        let result = self.host.reload(path);
        drop(capture);
        match result {
            Ok(banner) => Ok(self.finish_script_load(
                path,
                "Reloaded",
                banner.as_deref(),
                capture_callback_actions,
            )),
            Err(error) => Err(format!("{error:#}")),
        }
    }

    fn finish_script_load(
        &mut self,
        path: &Path,
        verb: &str,
        banner: Option<&str>,
        capture_callback_actions: bool,
    ) -> ScriptLoadActions {
        let mut actions = self.take_script_actions();
        let callback_actions = if capture_callback_actions {
            self.take_callback_actions()
        } else {
            Vec::new()
        };
        actions.push(lifecycle_notice(verb, &self.display_path(path), banner));
        ScriptLoadActions {
            actions,
            callback_actions,
        }
    }

    pub fn new(engine: E) -> anyhow::Result<Self> {
        Ok(Self {
            engine,
            host: ScriptHost::new(0)?,
            display_root: None,
            gmcp_baseline_specs: default_gmcp_baseline_specs(),
        })
    }

    /// Set the root used to shorten config-loaded script paths in notices.
    pub fn set_script_root(&mut self, root: Option<PathBuf>) {
        self.display_root = root;
    }

    /// Replace the host-owned GMCP baseline modules advertised by the handshake.
    pub fn set_gmcp_baseline(&mut self, modules: Option<&[String]>) {
        let specs = match modules {
            Some(modules) => modules.to_vec(),
            None => default_gmcp_baseline_specs(),
        };
        self.gmcp_baseline_specs = specs;
        self.host.set_gmcp_baseline(&self.gmcp_baseline_specs);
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
        let mut host = ScriptHost::new(now_ms)?;
        host.set_gmcp_baseline(&self.gmcp_baseline_specs);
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
                ConnectionEvent::Line(text) => Some(ScriptEvent::Line(text.clone())),
                ConnectionEvent::ServerLine(line) => Some(ScriptEvent::Line(line.text.clone())),
                ConnectionEvent::ServerPrompt(prompt) => {
                    Some(ScriptEvent::Prompt(prompt.text.clone()))
                }
                ConnectionEvent::Gmcp { module, raw, json } => Some(ScriptEvent::Gmcp {
                    module: module.clone(),
                    payload: raw.clone(),
                    json: json.clone(),
                }),
                ConnectionEvent::GmcpReady { .. } => Some(ScriptEvent::GmcpReady),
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
            if let Some(actions) = self.script_command(line) {
                return actions;
            }
            if let Some(actions) = self.host.on_input(line) {
                return actions.into_iter().map(map_action).collect();
            }
        }

        if let EngineEvent::Connection(ConnectionEvent::Line(text)) = &event {
            let styled = StyledLine::parse_ansi(text, false);
            let (script_actions, mutation) = self.host.on_line(&styled.plain_text(), false);
            let mutated = mutation.apply(styled);
            let mut actions = self.engine.apply(event);
            apply_print_mutation(&mut actions, mutated);
            actions.extend(script_actions.into_iter().map(map_action));
            return actions;
        }

        if let EngineEvent::Connection(ConnectionEvent::ServerLine(line)) = &event {
            let styled = StyledLine::parse_ansi(&line.text, false);
            let (script_actions, mutation) = self.host.on_line(&styled.plain_text(), false);
            let mutated = mutation.apply(styled);
            let mut actions = self.engine.apply(event);
            apply_server_line_mutation(&mut actions, mutated);
            actions.extend(script_actions.into_iter().map(map_action));
            return actions;
        }

        if let EngineEvent::Connection(ConnectionEvent::GmcpReady { advertised_specs }) = &event {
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

fn apply_print_mutation(actions: &mut Vec<EngineAction>, mutated: LineOutcome) {
    if mutated == LineOutcome::Unchanged {
        return;
    }
    let Some(index) = actions
        .iter()
        .position(|action| matches!(action, EngineAction::Print(_)))
    else {
        return;
    };
    match mutated {
        LineOutcome::Replace(text) => actions[index] = EngineAction::Print(text),
        LineOutcome::Gag => {
            actions.remove(index);
        }
        LineOutcome::Unchanged => {}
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
    fn script_command(&mut self, line: &str) -> Option<Vec<EngineAction>> {
        let (command, args) = Command::parse_for(CommandOwner::Script, line)?;
        Some(match command {
            Command::Globals => self.globals_command(args),
            Command::Scripts => self.scripts_command(args),
            _ => return None,
        })
    }

    fn load_command(&mut self, path: &str) -> Vec<EngineAction> {
        if path.is_empty() {
            return vec![EngineAction::Usage(Command::Scripts)];
        }
        match self.host.load(path) {
            Ok(banner) => {
                let mut actions = self.take_script_actions();
                actions.push(lifecycle_notice("Loaded", path, banner.as_deref()));
                actions
            }
            Err(error) => {
                tracing::error!(path = %path, %error, "script load failed");
                vec![EngineAction::Error(format!("load failed: {error:#}"))]
            }
        }
    }

    fn reload_command(&mut self, path: &str) -> Vec<EngineAction> {
        if path.is_empty() {
            return vec![EngineAction::Usage(Command::Scripts)];
        }
        match self.host.reload(path) {
            Ok(banner) => {
                let mut actions = self.take_script_actions();
                actions.push(lifecycle_notice("Reloaded", path, banner.as_deref()));
                actions
            }
            Err(error) => {
                tracing::error!(path = %path, %error, "script reload failed");
                vec![EngineAction::Error(format!("reload failed: {error:#}"))]
            }
        }
    }

    fn reload_all_scripts(&mut self) -> Vec<EngineAction> {
        let paths = self.host.loaded_paths_in_order();
        let old_ready = match self.reset_vm() {
            Ok(ready) => ready,
            Err(error) => {
                tracing::error!(%error, "script VM reset failed");
                return vec![EngineAction::Error(format!("reset failed: {error:#}"))];
            }
        };
        let mut actions = Vec::new();
        if paths.is_empty() {
            actions.push(EngineAction::Notice("no scripts loaded".to_owned()));
        }
        for path in paths {
            match self.host.load(&path) {
                Ok(banner) => {
                    actions.extend(self.take_script_actions());
                    actions.push(lifecycle_notice(
                        "Reloaded",
                        &self.display_path(&path),
                        banner.as_deref(),
                    ));
                }
                Err(error) => {
                    tracing::error!(path = %path.display(), %error, "script reload failed");
                    actions.push(EngineAction::Error(format!("reload failed: {error:#}")));
                }
            }
        }
        if old_ready {
            actions.extend(self.activate_connected_gmcp());
        }
        actions
    }

    fn globals_command(&mut self, args: &str) -> Vec<EngineAction> {
        if args.is_empty() {
            return vec![EngineAction::Usage(Command::Globals)];
        }
        let (subcommand, rest) = split_whitespace_token(args);
        match subcommand {
            "list" if rest.is_empty() => self.globals_list(),
            "show" => {
                let (name, extra) = split_whitespace_token(rest);
                if name.is_empty() || !extra.is_empty() {
                    vec![EngineAction::Usage(Command::Globals)]
                } else {
                    self.globals_show(name)
                }
            }
            "export" => {
                let (name, path) = split_whitespace_token(rest);
                if name.is_empty() || path.is_empty() {
                    vec![EngineAction::Usage(Command::Globals)]
                } else {
                    self.globals_export(name, path)
                }
            }
            "clear" => {
                let (name, extra) = split_whitespace_token(rest);
                if name.is_empty() || !extra.is_empty() {
                    vec![EngineAction::Usage(Command::Globals)]
                } else {
                    self.globals_clear(name)
                }
            }
            _ => vec![EngineAction::Usage(Command::Globals)],
        }
    }

    fn globals_list(&self) -> Vec<EngineAction> {
        let names = self.host.script_global_names();
        if names.is_empty() {
            vec![EngineAction::Notice("no globals".to_owned())]
        } else {
            vec![EngineAction::Notice(format!(
                "globals: {}",
                names.join(", ")
            ))]
        }
    }

    fn globals_show(&self, name: &str) -> Vec<EngineAction> {
        let snapshot = match self.host.global_json(name) {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) => {
                return vec![EngineAction::Error(format!("global not found: {name}"))];
            }
            Err(error) => {
                return vec![EngineAction::Error(format!("show failed: {error}"))];
            }
        };
        let json = match serde_json::to_string_pretty(&snapshot.value) {
            Ok(json) => json,
            Err(error) => {
                return vec![EngineAction::Error(format!("show failed: {error}"))];
            }
        };
        let bytes = json.len();
        let lines = json.lines().collect::<Vec<_>>();
        let total_lines = lines.len();
        let shown = total_lines.min(GLOBALS_SHOW_MAX_LINES);
        let mut output = String::new();
        for (index, line) in lines.iter().take(shown).enumerate() {
            if index > 0 {
                output.push('\n');
            }
            if index == 0 {
                output.push_str(name);
                output.push_str(" = ");
            }
            output.push_str(line);
        }
        output.push('\n');
        let line_suffix = if total_lines == 1 { "" } else { "s" };
        if shown < total_lines {
            if snapshot.truncated {
                output.push_str(&format!(
                    "... truncated: showing {shown} of {total_lines} partial lines; {bytes} bytes JSON (serialization budget reached)"
                ));
            } else {
                output.push_str(&format!(
                    "... truncated: showing {shown} of {total_lines} lines; {bytes} bytes JSON total"
                ));
            }
        } else if snapshot.truncated {
            output.push_str(&format!(
                "{name}: {bytes} bytes JSON, {total_lines} line{line_suffix}; serialization budget reached"
            ));
        } else {
            output.push_str(&format!(
                "{name}: {bytes} bytes JSON, {total_lines} line{line_suffix}"
            ));
        }
        let mut actions = vec![EngineAction::Notice(output)];
        if snapshot.key_collision {
            actions.push(lossy_json_warning(name));
        }
        actions
    }

    fn globals_clear(&self, name: &str) -> Vec<EngineAction> {
        match self.host.clear_global(name) {
            Ok(true) => vec![EngineAction::Notice(format!("Cleared {name}"))],
            Ok(false) => vec![EngineAction::Error(format!("global not found: {name}"))],
            Err(error) => vec![EngineAction::Error(format!("clear failed: {error}"))],
        }
    }

    fn globals_export(&mut self, name: &str, path: &str) -> Vec<EngineAction> {
        let snapshot = match self.host.global_json(name) {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) => {
                return vec![EngineAction::Error(format!("global not found: {name}"))];
            }
            Err(error) => {
                return vec![EngineAction::Error(format!("export failed: {error}"))];
            }
        };
        if snapshot.truncated {
            return vec![EngineAction::Error(
                "export failed: value exceeds JSON serialization budget".to_owned(),
            )];
        }
        let mut json = match serde_json::to_string_pretty(&snapshot.value) {
            Ok(json) => json,
            Err(error) => {
                return vec![EngineAction::Error(format!("export failed: {error}"))];
            }
        };
        json.push('\n');
        let bytes = json.len();
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return vec![EngineAction::Error(format!(
                    "export failed: file already exists: {path}"
                ))];
            }
            Err(error) => {
                return vec![EngineAction::Error(format!("export failed: {error}"))];
            }
        };
        if let Err(error) = std::io::Write::write_all(&mut file, json.as_bytes()) {
            drop(file);
            let _ = std::fs::remove_file(path);
            return vec![EngineAction::Error(format!("export failed: {error}"))];
        }
        let mut actions = vec![EngineAction::Notice(format!(
            "Exported {name} to {path} ({bytes} bytes)"
        ))];
        if snapshot.key_collision {
            actions.push(lossy_json_warning(name));
        }
        actions
    }

    fn scripts_command(&mut self, args: &str) -> Vec<EngineAction> {
        if args.is_empty() {
            return self.list_scripts();
        }
        let (subcommand, rest) = args
            .split_once(' ')
            .map_or((args, ""), |(subcommand, rest)| (subcommand, rest.trim()));
        match subcommand {
            "load" => self.load_command(rest),
            "reload" => self.reload_command(rest),
            "reload-all" if rest.is_empty() => self.reload_all_scripts(),
            _ => vec![EngineAction::Usage(Command::Scripts)],
        }
    }

    fn list_scripts(&self) -> Vec<EngineAction> {
        let scripts = self.host.scripts();
        if scripts.is_empty() {
            return vec![EngineAction::Notice("no scripts loaded".to_owned())];
        }
        scripts
            .into_iter()
            .map(|script| {
                EngineAction::Notice(format!(
                    "{}  triggers={} aliases={} timers={} gmcp={} gmcp_ready={}",
                    script.path.display(),
                    script.triggers,
                    script.aliases,
                    script.timers,
                    script.gmcp,
                    script.gmcp_ready,
                ))
            })
            .collect()
    }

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
    fn display_path(&self, path: &Path) -> String {
        if let Some(root) = &self.display_root
            && let Ok(relative) = path.strip_prefix(root)
        {
            return relative.display().to_string();
        }
        std::env::current_dir()
            .ok()
            .and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_path_buf))
            .unwrap_or_else(|| path.to_path_buf())
            .display()
            .to_string()
    }
}

fn lossy_json_warning(name: &str) -> EngineAction {
    EngineAction::Warning(format!(
        "{name}: multiple Lua table keys map to one JSON key; JSON is lossy"
    ))
}

fn split_whitespace_token(args: &str) -> (&str, &str) {
    match args.find(char::is_whitespace) {
        Some(index) => (&args[..index], args[index..].trim()),
        None => (args, ""),
    }
}

fn lifecycle_notice(verb: &str, path: &str, banner: Option<&str>) -> EngineAction {
    let mut text = format!("{verb}: {path}");
    if let Some(banner) = banner.filter(|banner| !banner.is_empty()) {
        text.push_str(" [");
        text.push_str(banner);
        text.push(']');
    }
    EngineAction::Notice(text)
}

fn map_action(action: ScriptAction) -> EngineAction {
    match action {
        ScriptAction::Print(text) => EngineAction::Print(text),
        ScriptAction::SendInput(text) => EngineAction::SubmitInput(text),
        ScriptAction::SendGmcp(text) => EngineAction::SendGmcp(text),
        ScriptAction::Notify { title, body } => EngineAction::Notify { title, body },
        ScriptAction::Error(text) => EngineAction::Error(text),
        ScriptAction::ReplaceHints(hints) => EngineAction::ReplaceHints(hints),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_engine::TelnetEngine;

    fn gmcp_ready() -> ConnectionEvent {
        ConnectionEvent::GmcpReady {
            advertised_specs: default_gmcp_baseline_specs(),
        }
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

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "go".to_owned(),
        )));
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
    fn script_actions_are_appended_to_engine_actions() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"
                    trigger_literal("hello", function()
                        echo("script")
                        send("look")
                        notify("title", "body")
                    end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));

        assert!(actions.contains(&EngineAction::Print("script".to_owned())));
        assert!(actions.contains(&EngineAction::SubmitInput("look".to_owned())));
        assert!(actions.contains(&EngineAction::Notify {
            title: Some("title".to_owned()),
            body: "body".to_owned(),
        }));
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

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let actions = engine.apply(EngineEvent::Input(format!(
            "/scripts load {}",
            path.display()
        )));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("Loaded: ")
        ));

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print("loaded".to_owned())));
    }

    #[test]
    fn scripts_reload_command_replaces_registrations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"trigger_literal("hello", function() echo("old") end)"#,
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine.apply(EngineEvent::Input(format!(
            "/scripts load {}",
            path.display()
        )));

        std::fs::write(
            &path,
            r#"trigger_literal("hello", function() echo("new") end)"#,
        )
        .unwrap();
        let actions = engine.apply(EngineEvent::Input(format!(
            "/scripts reload {}",
            path.display()
        )));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("Reloaded: ")
        ));
        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print("new".to_owned())));
        assert!(!actions.contains(&EngineAction::Print("old".to_owned())));
    }

    #[test]
    fn load_and_reload_notices_include_script_banners() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"script_banner(" first "); script_banner("second")"#,
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let actions = engine.load_script(&path).unwrap();
        assert_eq!(
            actions,
            [EngineAction::Notice(format!(
                "Loaded: {} [second]",
                path.display()
            ))]
        );

        std::fs::write(&path, r#"script_banner("third")"#).unwrap();
        let actions = engine.reload_script(&path).unwrap();
        assert_eq!(
            actions,
            [EngineAction::Notice(format!(
                "Reloaded: {} [third]",
                path.display()
            ))]
        );

        std::fs::write(&path, r#"script_banner("   ")"#).unwrap();
        let actions = engine.reload_script(&path).unwrap();
        assert_eq!(
            actions,
            [EngineAction::Notice(format!(
                "Reloaded: {}",
                path.display()
            ))]
        );
    }

    #[test]
    fn script_banner_rejects_multiline_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(&path, r#"script_banner("first\nsecond")"#).unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let actions = engine.apply(EngineEvent::Input(format!(
            "/scripts load {}",
            path.display()
        )));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)]
                if text.starts_with("load failed:") && text.contains("single line")
        ));
    }

    #[test]
    fn scripts_command_lists_loaded_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"
                trigger_literal("hello", function() end)
                alias_literal("go", function() end)
            "#,
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let actions = engine.apply(EngineEvent::Input("/scripts".to_owned()));
        assert_eq!(
            actions,
            [EngineAction::Notice("no scripts loaded".to_owned())]
        );

        engine.apply(EngineEvent::Input(format!(
            "/scripts load {}",
            path.display()
        )));
        let actions = engine.apply(EngineEvent::Input("/scripts".to_owned()));
        let listing = actions
            .iter()
            .filter_map(|action| match action {
                EngineAction::Notice(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(listing.len(), 1);
        assert!(listing[0].contains(&path.display().to_string()));
        assert!(listing[0].contains("triggers=1"));
        assert!(listing[0].contains("aliases=1"));
    }

    #[test]
    fn lifecycle_commands_reject_unloaded_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.luau");
        std::fs::write(&path, "echo('x')").unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let actions = engine.apply(EngineEvent::Input(format!(
            "/scripts reload {}",
            path.display()
        )));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.starts_with("reload failed:")
        ));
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
                        echo(tostring(counter))
                    end)
                "#,
            )
            .unwrap();

        let line = || EngineEvent::Connection(ConnectionEvent::Line("go".to_owned()));
        assert!(
            engine
                .apply(line())
                .contains(&EngineAction::Print("1".to_owned()))
        );
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpDisabled));
        engine.apply(EngineEvent::Connection(gmcp_ready()));
        assert!(
            engine
                .apply(line())
                .contains(&EngineAction::Print("2".to_owned()))
        );

        let mut fresh = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let actions = fresh.apply(line());
        assert!(!actions.contains(&EngineAction::Print("1".to_owned())));
        assert!(!actions.contains(&EngineAction::Print("2".to_owned())));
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
                r#"trigger_literal("hunter2", function() echo("leak") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::SecretInput);
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, EngineAction::Print(text) if text == "leak"))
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
        let actions = engine.apply(EngineEvent::Input(format!(
            "/scripts load {}",
            path.display()
        )));
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, EngineAction::SendGmcp(_)))
        );

        let actions = engine.apply(EngineEvent::Connection(gmcp_ready()));
        assert!(actions.contains(&EngineAction::SendGmcp(
            "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
        )));
    }

    #[test]
    fn reload_all_emits_single_supports_set_after_ready_callbacks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gmcp.luau");
        std::fs::write(
            &path,
            r#"gmcp.on_ready(function() gmcp.register("Group") end)"#,
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine.load_script(&path).unwrap();
        engine.apply(EngineEvent::Connection(gmcp_ready()));

        let actions = engine.apply(EngineEvent::Input("/scripts reload-all".to_owned()));
        let supports = actions
            .iter()
            .filter_map(|action| match action {
                EngineAction::SendGmcp(text) if text.starts_with("Core.Supports.Set") => {
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            supports,
            ["Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]"]
        );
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
        engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "go".to_owned(),
        )));

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpReady {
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
            r#"trigger_literal("good", function() echo("ok") end)"#,
        )
        .unwrap();
        std::fs::write(&bad, r#"trigger_literal("bad", function() end"#).unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine.apply(EngineEvent::Input(format!(
            "/scripts load {}",
            good.display()
        )));

        let actions = engine.apply(EngineEvent::Input(format!(
            "/scripts load {}",
            bad.display()
        )));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.starts_with("load failed:")
        ));

        assert!(
            engine
                .apply(EngineEvent::Connection(ConnectionEvent::Line(
                    "good".to_owned()
                )))
                .contains(&EngineAction::Print("ok".to_owned()))
        );
    }

    #[test]
    fn alias_consumes_input_before_the_engine() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "test.luau",
                r#"alias_literal("look", function() echo("alias") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Input("look".to_owned()));
        assert_eq!(actions, [EngineAction::Print("alias".to_owned())]);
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
                    alias_literal("look", function() echo("alias") end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "go".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::SubmitInput("look".to_owned())));
        assert!(!actions.contains(&EngineAction::Print("alias".to_owned())));
    }

    #[test]
    fn timer_actions_are_appended_to_tick_actions() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source("test.luau", r#"after(10, function() echo("timer") end)"#)
            .unwrap();

        let actions = engine.apply(EngineEvent::Tick(10));
        assert!(actions.contains(&EngineAction::Print("timer".to_owned())));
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

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "gmcp".to_owned(),
        )));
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
                        echo(tostring(gmcp.is_ready()) .. ":timer")
                    end)
                "#,
            )
            .unwrap();
        engine.apply(EngineEvent::Connection(gmcp_ready()));
        engine.apply(EngineEvent::Connection(ConnectionEvent::GmcpDisabled));

        let actions = engine.apply(EngineEvent::Tick(10));
        assert!(actions.contains(&EngineAction::Print("false:timer".to_owned())));
    }

    #[test]
    fn reload_all_preserves_script_clock_for_timers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("timer.luau");
        std::fs::write(&path, r#"after(5000, function() echo("timer") end)"#).unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine.apply(EngineEvent::Tick(300_000));
        engine.load_script(&path).unwrap();
        engine.apply(EngineEvent::Input("/scripts reload-all".to_owned()));

        assert!(engine.apply(EngineEvent::Tick(300_025)).is_empty());
        let actions = engine.apply(EngineEvent::Tick(305_000));
        assert!(actions.contains(&EngineAction::Print("timer".to_owned())));
    }

    #[test]
    fn scripts_reload_all_rebuilds_current_set_in_order_and_syncs_gmcp() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.luau");
        let second = dir.path().join("second.luau");
        let first_source = r#"
            shared = "old"
            gmcp.register("Group")
            trigger_literal("x", function() echo(shared .. ":a") end)
        "#;
        let second_source = r#"
            trigger_literal("y", function() echo((shared or "nil") .. ":b") end)
        "#;
        std::fs::write(&first, first_source).unwrap();
        std::fs::write(&second, second_source).unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine.apply(EngineEvent::Input(format!(
            "/scripts load {}",
            first.display()
        )));
        engine.apply(EngineEvent::Input(format!(
            "/scripts load {}",
            second.display()
        )));
        engine.apply(EngineEvent::Connection(gmcp_ready()));

        std::fs::write(&first, first_source.replace("old", "new")).unwrap();
        let actions = engine.apply(EngineEvent::Input("/scripts reload-all".to_owned()));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Reloaded:") && text.contains("first.luau")
        )));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Reloaded:") && text.contains("second.luau")
        )));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::SendGmcp(text)
                if text
                    == "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]"
        )));

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "x".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print("new:a".to_owned())));
        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "y".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print("new:b".to_owned())));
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
                    trigger_literal("go", function() echo("kept") end)
                "#,
            )
            .unwrap();
        engine.apply(EngineEvent::Connection(gmcp_ready()));
        engine.apply(EngineEvent::Connection(
            ConnectionEvent::gmcp(b"Char.Vitals {\"hp\":10}").unwrap(),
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
                .apply(EngineEvent::Connection(ConnectionEvent::Line(
                    "go".to_owned()
                )))
                .contains(&EngineAction::Print("kept".to_owned()))
        );
        engine
            .host_mut()
            .load_source(
                "check.luau",
                r#"trigger_literal("check", function()
                    echo(tostring(gmcp.is_ready()) .. ":" .. tostring(gmcp.Char.Vitals.hp))
                end)"#,
            )
            .unwrap();
        assert!(
            engine
                .apply(EngineEvent::Connection(ConnectionEvent::Line(
                    "check".to_owned()
                )))
                .contains(&EngineAction::Print("true:10".to_owned()))
        );
    }

    #[test]
    fn reset_vm_preserves_connection_state_and_runs_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.luau");
        std::fs::write(
            &path,
            r#"
                connection.on_connect(function() echo("late connect") end)
                connection.on_disconnect(function() echo("disconnect hook") end)
            "#,
        )
        .unwrap();

        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let _ = engine.connection_connected();
        assert!(!engine.reset_vm().unwrap());
        let actions = engine.load_script(&path).unwrap();
        assert!(actions.contains(&EngineAction::Print("late connect".to_owned())));
        let actions = engine.connection_disconnected();
        assert!(actions.contains(&EngineAction::Print("disconnect hook".to_owned())));
        assert!(engine.connection_disconnected().is_empty());
    }

    #[test]
    fn gmcp_ready_reaches_the_script_host() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "ready.luau",
                r#"gmcp.on_ready(function() echo("ready") end)"#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(gmcp_ready()));
        assert!(actions.contains(&EngineAction::Print("ready".to_owned())));
    }

    #[test]
    fn gmcp_subnegotiation_reaches_script_object_access() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "vitals.luau",
                r#"gmcp.receive("Char.Vitals", function(data) echo(tostring(data.hp)) end)"#,
            )
            .unwrap();
        engine.apply(EngineEvent::Connection(gmcp_ready()));

        let actions = engine.apply(EngineEvent::Connection(
            ConnectionEvent::gmcp(b"Char.Vitals {\"hp\":10}").unwrap(),
        ));
        assert!(actions.contains(&EngineAction::Print("10".to_owned())));
    }

    #[test]
    fn reset_connection_keeps_script_registrations() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "state.luau",
                r#"trigger_literal("go", function() echo("kept") end)"#,
            )
            .unwrap();
        engine.apply(EngineEvent::Connection(gmcp_ready()));

        engine.reset_connection();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "go".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print("kept".to_owned())));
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
                        echo("gmcp")
                    end)
                "#,
            )
            .unwrap();
        engine.apply(EngineEvent::Connection(gmcp_ready()));

        let actions = engine.apply(EngineEvent::Connection(
            ConnectionEvent::gmcp(b"Char.Vitals {\"hp\":10}").unwrap(),
        ));

        assert!(actions.contains(&EngineAction::Print("gmcp".to_owned())));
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

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print("goodbye".to_owned())));
        assert!(!actions.contains(&EngineAction::Print("hello".to_owned())));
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

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hidden".to_owned(),
        )));
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, EngineAction::Print(_)))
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

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "hello".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print(
            "\x1b[38;2;255;0;0mhello!\x1b[0m".to_owned()
        )));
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

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::Line(
            "one two".to_owned(),
        )));
        assert!(actions.contains(&EngineAction::Print("one \x1b[1mtwo\x1b[0m".to_owned())));
    }

    #[test]
    fn globals_list_show_and_export_json() {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        assert_eq!(
            engine.apply(EngineEvent::Input("/globals list".to_owned())),
            [EngineAction::Notice("no globals".to_owned())]
        );
        engine
            .host_mut()
            .load_source(
                "globals.luau",
                r#"
                    answer = 42
                    mume_state = { hp = 42, tags = { "a", "b" }, nested = { ok = true } }
                    callback = function() end
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Input("/globals list".to_owned()));
        assert_eq!(
            actions,
            [EngineAction::Notice(
                "globals: answer, callback, mume_state".to_owned()
            )]
        );

        let actions = engine.apply(EngineEvent::Input("/globals show mume_state".to_owned()));
        let [EngineAction::Notice(text)] = actions.as_slice() else {
            panic!("expected one notice, got {actions:?}");
        };
        assert!(text.starts_with("mume_state = {\n"));
        assert!(text.contains("\"hp\": 42"));
        assert!(text.contains("\"tags\": [\n    \"a\",\n    \"b\"\n  ]"));
        assert!(text.contains("bytes JSON"));

        let export = dir.path().join("state.json");
        let actions = engine.apply(EngineEvent::Input(format!(
            "/globals export mume_state {}",
            export.display()
        )));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)]
                if text.starts_with("Exported mume_state to ") && text.contains("bytes")
        ));
        let contents = std::fs::read_to_string(&export).unwrap();
        assert!(contents.ends_with('\n'));
        let value: serde_json::Value = serde_json::from_str(&contents).unwrap();
        assert_eq!(value["hp"], 42);
        assert_eq!(value["tags"], serde_json::json!(["a", "b"]));
        assert_eq!(value["nested"]["ok"], true);

        let actions = engine.apply(EngineEvent::Input(format!(
            "/globals export mume_state {}",
            export.display()
        )));
        assert_eq!(
            actions,
            [EngineAction::Error(format!(
                "export failed: file already exists: {}",
                export.display()
            ))]
        );
        assert_eq!(std::fs::read_to_string(&export).unwrap(), contents);

        let missing = dir.path().join("missing.json");
        assert_eq!(
            engine.apply(EngineEvent::Input(format!(
                "/globals export missing {}",
                missing.display()
            ))),
            [EngineAction::Error("global not found: missing".to_owned())]
        );
        assert!(!missing.exists());
    }

    #[test]
    fn globals_clear_removes_script_global_and_protects_host_globals() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "globals.luau",
                r#"
                    transient = { value = 1 }
                    kept = 2
                "#,
            )
            .unwrap();

        assert_eq!(
            engine.apply(EngineEvent::Input("/globals clear transient".to_owned())),
            [EngineAction::Notice("Cleared transient".to_owned())]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/globals list".to_owned())),
            [EngineAction::Notice("globals: kept".to_owned())]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/globals show transient".to_owned())),
            [EngineAction::Error(
                "global not found: transient".to_owned()
            )]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/globals clear transient".to_owned())),
            [EngineAction::Error(
                "global not found: transient".to_owned()
            )]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/globals clear gmcp".to_owned())),
            [EngineAction::Error(
                "clear failed: cannot clear standard or host API global: gmcp".to_owned()
            )]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/globals clear kept extra".to_owned())),
            [EngineAction::Usage(Command::Globals)]
        );
    }

    #[test]
    fn globals_show_and_export_warn_on_json_key_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let export = dir.path().join("collision.json");
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "globals.luau",
                r#"
                    collision = {}
                    collision[1] = "integer"
                    collision["1"] = "string"
                    collision[true] = "boolean"
                    collision["true"] = "boolean-string"
                    local a, b = {}, {}
                    collision[a] = "table-a"
                    collision[b] = "table-b"
                "#,
            )
            .unwrap();
        let warning = EngineAction::Warning(
            "collision: multiple Lua table keys map to one JSON key; JSON is lossy".to_owned(),
        );

        let actions = engine.apply(EngineEvent::Input("/globals show collision".to_owned()));
        assert!(actions.contains(&warning));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("collision = {")
        )));

        let actions = engine.apply(EngineEvent::Input(format!(
            "/globals export collision {}",
            export.display()
        )));
        assert!(actions.contains(&warning));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("Exported collision to ")
        )));
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&export).unwrap()).unwrap();
        assert_eq!(value.as_object().unwrap().len(), 3);
    }

    #[test]
    fn globals_show_truncates_cycles_and_rejects_bad_usage() {
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        let mut source = String::from("big = {");
        for index in 1..=30 {
            source.push_str(&format!("k{index:02} = {index}, "));
        }
        source.push_str("}; cycle = {}; cycle.self = cycle");
        engine
            .host_mut()
            .load_source("globals.luau", &source)
            .unwrap();

        let actions = engine.apply(EngineEvent::Input("/globals show big".to_owned()));
        let [EngineAction::Notice(text)] = actions.as_slice() else {
            panic!("expected one notice, got {actions:?}");
        };
        assert_eq!(text.lines().count(), GLOBALS_SHOW_MAX_LINES + 1);
        assert!(text.contains("... truncated: showing 20 of "));
        assert!(text.contains("bytes JSON total"));

        let actions = engine.apply(EngineEvent::Input("/globals show cycle".to_owned()));
        let [EngineAction::Notice(text)] = actions.as_slice() else {
            panic!("expected one notice, got {actions:?}");
        };
        assert!(text.contains("\"<cycle>\""));

        assert_eq!(
            engine.apply(EngineEvent::Input("/globals show missing".to_owned())),
            [EngineAction::Error("global not found: missing".to_owned())]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/globals".to_owned())),
            [EngineAction::Usage(Command::Globals)]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/globals list extra".to_owned())),
            [EngineAction::Usage(Command::Globals)]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/globals show".to_owned())),
            [EngineAction::Usage(Command::Globals)]
        );
        assert_eq!(
            engine.apply(EngineEvent::Input("/globals export name".to_owned())),
            [EngineAction::Usage(Command::Globals)]
        );
    }

    #[test]
    fn globals_serialization_budget_marks_show_and_fails_export() {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = ScriptedEngine::new(TelnetEngine::new()).unwrap();
        engine
            .host_mut()
            .load_source(
                "budget.luau",
                r#"
                    huge = {}
                    for i = 1, 10001 do huge[i] = i end
                    huge_string = string.rep("x", 3 * 1024 * 1024)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Input("/globals show huge".to_owned()));
        let [EngineAction::Notice(text)] = actions.as_slice() else {
            panic!("expected one notice, got {actions:?}");
        };
        assert!(text.contains("partial lines"));
        assert!(text.contains("serialization budget reached"));

        let export = dir.path().join("huge.json");
        let actions = engine.apply(EngineEvent::Input(format!(
            "/globals export huge {}",
            export.display()
        )));
        assert_eq!(
            actions,
            [EngineAction::Error(
                "export failed: value exceeds JSON serialization budget".to_owned()
            )]
        );
        assert!(!export.exists());

        let actions = engine.apply(EngineEvent::Input("/globals show huge_string".to_owned()));
        let [EngineAction::Notice(text)] = actions.as_slice() else {
            panic!("expected one notice, got {actions:?}");
        };
        assert!(text.starts_with("huge_string = \"<truncated>\""));
        assert!(text.contains("serialization budget reached"));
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
                            echo("prompt mutation rejected")
                        end
                    end)
                "#,
            )
            .unwrap();

        let actions = engine.apply(EngineEvent::Connection(ConnectionEvent::ServerPrompt(
            halbarad_connection::ServerPrompt {
                text: "prompt".to_owned(),
                generation: 1,
            },
        )));
        assert!(actions.contains(&EngineAction::Print("prompt mutation rejected".to_owned())));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::ServerPrompt(prompt) if prompt.text == "prompt"
        )));
    }
}
