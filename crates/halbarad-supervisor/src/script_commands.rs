use std::io::Write;
use std::path::Path;

use halbarad_engine::{EngineAction, TelnetEngine};
use halbarad_script::ScriptedEngine;
use halbarad_slash_commands::Command;

use super::session::SessionLifecycle;

const GLOBALS_SHOW_MAX_LINES: usize = 20;

pub(super) fn handle(
    session: &mut SessionLifecycle,
    command: Command,
    args: &str,
    script_root: Option<&Path>,
) -> Vec<EngineAction> {
    match command {
        Command::Globals => globals_command(session.engine_mut(), args),
        Command::Scripts => scripts_command(session, args, script_root),
        _ => unreachable!("script command handler only receives /scripts and /globals"),
    }
}

fn load_command(engine: &mut ScriptedEngine<TelnetEngine>, path: &str) -> Vec<EngineAction> {
    if path.is_empty() {
        return vec![EngineAction::Usage(Command::Scripts)];
    }
    match engine.load_script_strict(path) {
        Ok(outcome) => {
            let mut actions = outcome.actions;
            actions.push(lifecycle_notice("Loaded", path, outcome.banner.as_deref()));
            actions
        }
        Err(error) => {
            tracing::error!(path = %path, %error, "script load failed");
            vec![EngineAction::Error(format!("load failed: {error}"))]
        }
    }
}

fn reload_command(engine: &mut ScriptedEngine<TelnetEngine>, path: &str) -> Vec<EngineAction> {
    if path.is_empty() {
        return vec![EngineAction::Usage(Command::Scripts)];
    }
    match engine.reload_script(path) {
        Ok(outcome) => {
            let mut actions = outcome.actions;
            actions.push(lifecycle_notice(
                "Reloaded",
                path,
                outcome.banner.as_deref(),
            ));
            actions
        }
        Err(error) => {
            tracing::error!(path = %path, %error, "script reload failed");
            vec![EngineAction::Error(format!("reload failed: {error}"))]
        }
    }
}

fn reset_scripts(session: &mut SessionLifecycle) -> Vec<EngineAction> {
    let reset = match session.begin_vm_reset() {
        Ok(reset) => reset,
        Err(error) => {
            tracing::error!(%error, "script VM reset failed");
            return vec![EngineAction::Error(format!("reset failed: {error:#}"))];
        }
    };
    let mut actions = session.finish_vm_reset(reset, Vec::new());
    actions.push(EngineAction::Notice("Reset: script VM cleared".to_owned()));
    actions
}

fn rebuild_scripts(
    session: &mut SessionLifecycle,
    script_root: Option<&Path>,
) -> Vec<EngineAction> {
    let paths = session.engine().loaded_script_paths_in_order();
    let reset = match session.begin_vm_reset() {
        Ok(reset) => reset,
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
        let result = session.engine_mut().load_script_strict(&path);
        match result {
            Ok(outcome) => {
                actions.extend(outcome.actions);
                actions.push(lifecycle_notice(
                    "Reloaded",
                    &display_script_path(&path, script_root),
                    outcome.banner.as_deref(),
                ));
            }
            Err(error) => {
                tracing::error!(path = %path.display(), %error, "script reload failed");
                actions.push(EngineAction::Error(format!("reload failed: {error}")));
            }
        }
    }
    session.finish_vm_reset(reset, actions)
}

fn globals_command(engine: &mut ScriptedEngine<TelnetEngine>, args: &str) -> Vec<EngineAction> {
    if args.is_empty() {
        return vec![EngineAction::Usage(Command::Globals)];
    }
    let (subcommand, rest) = split_whitespace_token(args);
    match subcommand {
        "list" if rest.is_empty() => globals_list(engine),
        "show" => {
            let (name, extra) = split_whitespace_token(rest);
            if name.is_empty() || !extra.is_empty() {
                vec![EngineAction::Usage(Command::Globals)]
            } else {
                globals_show(engine, name)
            }
        }
        "export" => {
            let (name, path) = split_whitespace_token(rest);
            if name.is_empty() || path.is_empty() {
                vec![EngineAction::Usage(Command::Globals)]
            } else {
                globals_export(engine, name, path)
            }
        }
        "clear" => {
            let (name, extra) = split_whitespace_token(rest);
            if name.is_empty() || !extra.is_empty() {
                vec![EngineAction::Usage(Command::Globals)]
            } else {
                globals_clear(engine, name)
            }
        }
        _ => vec![EngineAction::Usage(Command::Globals)],
    }
}

fn globals_list(engine: &ScriptedEngine<TelnetEngine>) -> Vec<EngineAction> {
    let names = engine.script_global_names();
    if names.is_empty() {
        vec![EngineAction::Notice("no globals".to_owned())]
    } else {
        vec![EngineAction::Notice(format!(
            "globals: {}",
            names.join(", ")
        ))]
    }
}

fn globals_show(engine: &ScriptedEngine<TelnetEngine>, name: &str) -> Vec<EngineAction> {
    let snapshot = match engine.global_json(name) {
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

fn globals_clear(engine: &ScriptedEngine<TelnetEngine>, name: &str) -> Vec<EngineAction> {
    match engine.clear_global(name) {
        Ok(true) => vec![EngineAction::Notice(format!("Cleared {name}"))],
        Ok(false) => vec![EngineAction::Error(format!("global not found: {name}"))],
        Err(error) => vec![EngineAction::Error(format!("clear failed: {error}"))],
    }
}

fn globals_export(
    engine: &ScriptedEngine<TelnetEngine>,
    name: &str,
    path: &str,
) -> Vec<EngineAction> {
    let snapshot = match engine.global_json(name) {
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
    if let Err(error) = file.write_all(json.as_bytes()) {
        drop(file);
        if let Err(cleanup_error) = std::fs::remove_file(path) {
            tracing::warn!(
                path = %path,
                error = %cleanup_error,
                "failed to remove partial globals export"
            );
        }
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

fn scripts_command(
    session: &mut SessionLifecycle,
    args: &str,
    script_root: Option<&Path>,
) -> Vec<EngineAction> {
    if args.is_empty() {
        return list_scripts(session.engine());
    }
    let (subcommand, rest) = args
        .split_once(' ')
        .map_or((args, ""), |(subcommand, rest)| (subcommand, rest.trim()));
    match subcommand {
        "load" => load_command(session.engine_mut(), rest),
        "reload" => reload_command(session.engine_mut(), rest),
        "reset" if rest.is_empty() => reset_scripts(session),
        "rebuild" if rest.is_empty() => rebuild_scripts(session, script_root),
        _ => vec![EngineAction::Usage(Command::Scripts)],
    }
}

fn list_scripts(engine: &ScriptedEngine<TelnetEngine>) -> Vec<EngineAction> {
    let scripts = engine.scripts();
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

pub(super) fn display_script_path(path: &Path, script_root: Option<&Path>) -> String {
    if let Some(root) = script_root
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

pub(super) fn lifecycle_notice(verb: &str, path: &str, banner: Option<&str>) -> EngineAction {
    let mut text = format!("{verb}: {path}");
    if let Some(banner) = banner.filter(|banner| !banner.is_empty()) {
        text.push_str(" [");
        text.push_str(banner);
        text.push(']');
    }
    EngineAction::Notice(text)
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

#[cfg(test)]
mod tests {
    use super::*;
    use halbarad_engine::{Engine, EngineEvent, TelnetEngine};
    use halbarad_protocol::{ProtocolEvent, ServerLine};
    use halbarad_slash_commands::CommandOwner;
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn run(engine: &mut SessionLifecycle, line: &str) -> Vec<EngineAction> {
        let (command, args) = Command::parse_for(CommandOwner::App, line).expect("known command");
        handle(engine, command, args, None)
    }

    fn script_file(dir: &TempDir, name: &str, source: &str) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, source).unwrap();
        path
    }

    fn server_line(text: &str) -> EngineEvent {
        EngineEvent::Connection(ProtocolEvent::ServerLine(ServerLine {
            text: text.to_owned(),
            generation: 1,
        }))
    }

    fn gmcp_ready() -> EngineEvent {
        EngineEvent::Connection(ProtocolEvent::GmcpReady {
            advertised_specs: vec![
                "Core 1".to_owned(),
                "Char 1".to_owned(),
                "Room 1".to_owned(),
            ],
        })
    }

    #[test]
    fn load_command_loads_a_file_without_reaching_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(
            &dir,
            "script.luau",
            "trigger_literal('hello', function() print('loaded') end)",
        );

        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        let actions = run(&mut engine, &format!("/scripts load {}", path.display()));
        assert_eq!(
            actions,
            [EngineAction::Notice(format!("Loaded: {}", path.display()))]
        );

        let actions = engine.engine_mut().apply(server_line("hello"));
        assert!(actions.contains(&EngineAction::ScriptOutput("loaded".to_owned())));
    }

    #[test]
    fn scripts_reload_command_replaces_registrations() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(
            &dir,
            "script.luau",
            r#"trigger_literal("hello", function() print("old") end)"#,
        );

        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        run(&mut engine, &format!("/scripts load {}", path.display()));

        std::fs::write(
            &path,
            r#"trigger_literal("hello", function() print("new") end)"#,
        )
        .unwrap();
        let actions = run(&mut engine, &format!("/scripts reload {}", path.display()));
        assert_eq!(
            actions,
            [EngineAction::Notice(format!(
                "Reloaded: {}",
                path.display()
            ))]
        );
        let actions = engine.engine_mut().apply(server_line("hello"));
        assert!(actions.contains(&EngineAction::ScriptOutput("new".to_owned())));
        assert!(!actions.contains(&EngineAction::ScriptOutput("old".to_owned())));
    }

    #[test]
    fn load_and_reload_notices_include_script_banners() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(
            &dir,
            "script.luau",
            r#"script_banner(" first "); script_banner("second")"#,
        );

        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        let actions = run(&mut engine, &format!("/scripts load {}", path.display()));
        assert_eq!(
            actions,
            [EngineAction::Notice(format!(
                "Loaded: {} [second]",
                path.display()
            ))]
        );

        std::fs::write(&path, r#"script_banner("third")"#).unwrap();
        let actions = run(&mut engine, &format!("/scripts reload {}", path.display()));
        assert_eq!(
            actions,
            [EngineAction::Notice(format!(
                "Reloaded: {} [third]",
                path.display()
            ))]
        );

        std::fs::write(&path, r#"script_banner("   ")"#).unwrap();
        let actions = run(&mut engine, &format!("/scripts reload {}", path.display()));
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
        let path = script_file(&dir, "script.luau", r#"script_banner("first\nsecond")"#);

        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        let actions = run(&mut engine, &format!("/scripts load {}", path.display()));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)]
                if text.starts_with("load failed:") && text.contains("single line")
        ));
    }

    #[test]
    fn scripts_command_lists_loaded_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(
            &dir,
            "script.luau",
            r#"
                trigger_literal("hello", function() end)
                alias_literal("go", function() end)
            "#,
        );

        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        let actions = run(&mut engine, "/scripts");
        assert_eq!(
            actions,
            [EngineAction::Notice("no scripts loaded".to_owned())]
        );

        run(&mut engine, &format!("/scripts load {}", path.display()));
        let actions = run(&mut engine, "/scripts");
        let listing = actions
            .iter()
            .filter_map(|action| match action {
                EngineAction::Notice(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(listing.len(), 1);
        let canonical = std::fs::canonicalize(&path).unwrap();
        assert!(listing[0].contains(&canonical.display().to_string()));
        assert!(listing[0].contains("triggers=1"));
        assert!(listing[0].contains("aliases=1"));
    }

    #[test]
    fn lifecycle_commands_reject_unloaded_paths_and_bad_usage() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(&dir, "missing.luau", "print('x')");

        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        let actions = run(&mut engine, &format!("/scripts reload {}", path.display()));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.starts_with("reload failed:")
        ));

        assert_eq!(
            run(&mut engine, "/scripts load"),
            [EngineAction::Usage(Command::Scripts)]
        );
        assert_eq!(
            run(&mut engine, "/scripts rebuild extra"),
            [EngineAction::Usage(Command::Scripts)]
        );
        assert_eq!(
            run(&mut engine, "/scripts bogus"),
            [EngineAction::Usage(Command::Scripts)]
        );
    }

    #[test]
    fn scripts_load_rejects_duplicate_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(&dir, "script.luau", "x = 1");

        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        run(&mut engine, &format!("/scripts load {}", path.display()));
        let actions = run(&mut engine, &format!("/scripts load {}", path.display()));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.starts_with("load failed:")
        ));
    }

    #[test]
    fn rebuild_emits_single_supports_set_after_ready_callbacks() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(
            &dir,
            "gmcp.luau",
            r#"gmcp.on_ready(function() gmcp.register("Group") end)"#,
        );

        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        engine.engine_mut().load_script(&path).unwrap();
        engine.engine_mut().apply(gmcp_ready());

        let actions = run(&mut engine, "/scripts rebuild");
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
    fn rebuild_preserves_script_clock_and_empty_notice() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(
            &dir,
            "timer.luau",
            r#"after(5000, function() print("timer") end)"#,
        );

        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        assert_eq!(
            run(&mut engine, "/scripts rebuild"),
            [
                EngineAction::ClearCharacter,
                EngineAction::Notice("no scripts loaded".to_owned())
            ]
        );
        engine.engine_mut().apply(EngineEvent::Tick(300_000));
        engine.engine_mut().load_script(&path).unwrap();
        run(&mut engine, "/scripts rebuild");

        assert!(
            engine
                .engine_mut()
                .apply(EngineEvent::Tick(300_025))
                .is_empty()
        );
        let actions = engine.engine_mut().apply(EngineEvent::Tick(305_000));
        assert!(actions.contains(&EngineAction::ScriptOutput("timer".to_owned())));
    }

    #[test]
    fn rebuild_clears_stale_character_before_scripts_republish() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(&dir, "context.luau", r#"context.set_character("Helfric")"#);

        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        run(&mut engine, &format!("/scripts load {}", path.display()));
        let actions = run(&mut engine, "/scripts rebuild");
        let clear = actions
            .iter()
            .position(|action| matches!(action, EngineAction::ClearCharacter))
            .expect("rebuild must clear stale character identity");
        let set = actions
            .iter()
            .position(
                |action| matches!(action, EngineAction::SetCharacter(name) if name == "Helfric"),
            )
            .expect("fresh script must republish character identity");
        assert!(clear < set);
    }

    #[test]
    fn scripts_rebuild_rebuilds_current_set_in_order_and_syncs_gmcp() {
        let dir = tempfile::tempdir().unwrap();
        let first = script_file(
            &dir,
            "first.luau",
            r#"
                shared = "old"
                gmcp.register("Group")
                trigger_literal("x", function() print(shared .. ":a") end)
            "#,
        );
        let second = script_file(
            &dir,
            "second.luau",
            r#"
                trigger_literal("y", function() print((shared or "nil") .. ":b") end)
            "#,
        );

        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        run(&mut engine, &format!("/scripts load {}", first.display()));
        run(&mut engine, &format!("/scripts load {}", second.display()));
        engine.engine_mut().apply(gmcp_ready());

        let first_source = std::fs::read_to_string(&first)
            .unwrap()
            .replace("old", "new");
        std::fs::write(&first, first_source).unwrap();
        let actions = run(&mut engine, "/scripts rebuild");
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

        let actions = engine.engine_mut().apply(server_line("x"));
        assert!(actions.contains(&EngineAction::ScriptOutput("new:a".to_owned())));
        let actions = engine.engine_mut().apply(server_line("y"));
        assert!(actions.contains(&EngineAction::ScriptOutput("new:b".to_owned())));
    }

    #[test]
    fn scripts_reset_clears_vm_and_character_context() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(&dir, "marker.luau", r#"marker = "kept""#);

        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        run(&mut engine, &format!("/scripts load {}", path.display()));
        assert_eq!(engine.engine().scripts().len(), 1);

        assert_eq!(
            run(&mut engine, "/scripts reset"),
            [
                EngineAction::ClearCharacter,
                EngineAction::Notice("Reset: script VM cleared".to_owned())
            ]
        );
        assert!(engine.engine().scripts().is_empty());
        assert_eq!(
            run(&mut engine, "/scripts load"),
            [EngineAction::Usage(Command::Scripts)]
        );
    }

    fn load_globals(engine: &mut SessionLifecycle, source: &str) {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(&dir, "globals.luau", source);
        engine.engine_mut().load_script(&path).unwrap();
    }

    #[test]
    fn globals_list_show_and_export_json() {
        let dir = tempfile::tempdir().unwrap();
        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        assert_eq!(
            run(&mut engine, "/globals list"),
            [EngineAction::Notice("no globals".to_owned())]
        );
        load_globals(
            &mut engine,
            r#"
                answer = 42
                mume_state = { hp = 42, tags = { "a", "b" }, nested = { ok = true } }
                callback = function() end
            "#,
        );

        let actions = run(&mut engine, "/globals list");
        assert_eq!(
            actions,
            [EngineAction::Notice(
                "globals: answer, callback, mume_state".to_owned()
            )]
        );

        let actions = run(&mut engine, "/globals show mume_state");
        let [EngineAction::Notice(text)] = actions.as_slice() else {
            panic!("expected one notice, got {actions:?}");
        };
        assert!(text.starts_with("mume_state = {\n"));
        assert!(text.contains("\"hp\": 42"));
        assert!(text.contains("\"tags\": [\n    \"a\",\n    \"b\"\n  ]"));
        assert!(text.contains("bytes JSON"));

        let export = dir.path().join("state.json");
        let actions = run(
            &mut engine,
            &format!("/globals export mume_state {}", export.display()),
        );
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

        let actions = run(
            &mut engine,
            &format!("/globals export mume_state {}", export.display()),
        );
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
            run(
                &mut engine,
                &format!("/globals export missing {}", missing.display())
            ),
            [EngineAction::Error("global not found: missing".to_owned())]
        );
        assert!(!missing.exists());
    }

    #[test]
    fn globals_clear_removes_script_global_and_protects_host_globals() {
        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        load_globals(
            &mut engine,
            r#"
                transient = { value = 1 }
                kept = 2
            "#,
        );

        assert_eq!(
            run(&mut engine, "/globals clear transient"),
            [EngineAction::Notice("Cleared transient".to_owned())]
        );
        assert_eq!(
            run(&mut engine, "/globals list"),
            [EngineAction::Notice("globals: kept".to_owned())]
        );
        assert_eq!(
            run(&mut engine, "/globals show transient"),
            [EngineAction::Error(
                "global not found: transient".to_owned()
            )]
        );
        assert_eq!(
            run(&mut engine, "/globals clear transient"),
            [EngineAction::Error(
                "global not found: transient".to_owned()
            )]
        );
        assert_eq!(
            run(&mut engine, "/globals clear gmcp"),
            [EngineAction::Error(
                "clear failed: cannot clear standard or host API global: gmcp".to_owned()
            )]
        );
        assert_eq!(
            run(&mut engine, "/globals clear kept extra"),
            [EngineAction::Usage(Command::Globals)]
        );
    }

    #[test]
    fn globals_show_and_export_warn_on_json_key_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let export = dir.path().join("collision.json");
        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        load_globals(
            &mut engine,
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
        );
        let warning = EngineAction::Warning(
            "collision: multiple Lua table keys map to one JSON key; JSON is lossy".to_owned(),
        );

        let actions = run(&mut engine, "/globals show collision");
        assert!(actions.contains(&warning));
        assert!(actions.iter().any(|action| matches!(
            action,
            EngineAction::Notice(text) if text.starts_with("collision = {")
        )));

        let actions = run(
            &mut engine,
            &format!("/globals export collision {}", export.display()),
        );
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
        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        let mut source = String::from("big = {");
        for index in 1..=30 {
            source.push_str(&format!("k{index:02} = {index}, "));
        }
        source.push_str("}; cycle = {}; cycle.self = cycle");
        load_globals(&mut engine, &source);

        let actions = run(&mut engine, "/globals show big");
        let [EngineAction::Notice(text)] = actions.as_slice() else {
            panic!("expected one notice, got {actions:?}");
        };
        assert_eq!(text.lines().count(), GLOBALS_SHOW_MAX_LINES + 1);
        assert!(text.contains("... truncated: showing 20 of "));
        assert!(text.contains("bytes JSON total"));

        let actions = run(&mut engine, "/globals show cycle");
        let [EngineAction::Notice(text)] = actions.as_slice() else {
            panic!("expected one notice, got {actions:?}");
        };
        assert!(text.contains("\"<cycle>\""));

        assert_eq!(
            run(&mut engine, "/globals show missing"),
            [EngineAction::Error("global not found: missing".to_owned())]
        );
        assert_eq!(
            run(&mut engine, "/globals"),
            [EngineAction::Usage(Command::Globals)]
        );
        assert_eq!(
            run(&mut engine, "/globals list extra"),
            [EngineAction::Usage(Command::Globals)]
        );
        assert_eq!(
            run(&mut engine, "/globals show"),
            [EngineAction::Usage(Command::Globals)]
        );
        assert_eq!(
            run(&mut engine, "/globals export name"),
            [EngineAction::Usage(Command::Globals)]
        );
    }

    #[test]
    fn globals_serialization_budget_marks_show_and_fails_export() {
        let dir = tempfile::tempdir().unwrap();
        let mut engine =
            SessionLifecycle::new(ScriptedEngine::new(TelnetEngine::new()).unwrap(), None);
        load_globals(
            &mut engine,
            r#"
                huge = {}
                for i = 1, 10001 do huge[i] = i end
                huge_string = string.rep("x", 3 * 1024 * 1024)
            "#,
        );

        let actions = run(&mut engine, "/globals show huge");
        let [EngineAction::Notice(text)] = actions.as_slice() else {
            panic!("expected one notice, got {actions:?}");
        };
        assert!(text.contains("partial lines"));
        assert!(text.contains("serialization budget reached"));

        let export = dir.path().join("huge.json");
        let actions = run(
            &mut engine,
            &format!("/globals export huge {}", export.display()),
        );
        assert_eq!(
            actions,
            [EngineAction::Error(
                "export failed: value exceeds JSON serialization budget".to_owned()
            )]
        );
        assert!(!export.exists());

        let actions = run(&mut engine, "/globals show huge_string");
        let [EngineAction::Notice(text)] = actions.as_slice() else {
            panic!("expected one notice, got {actions:?}");
        };
        assert!(text.starts_with("huge_string = \"<truncated>\""));
        assert!(text.contains("serialization budget reached"));
    }
}
