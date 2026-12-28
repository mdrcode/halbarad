use std::io::Write;

use halbarad_engine::EngineAction;
use halbarad_script::{GlobalSnapshot, PreparedScriptOperation, ScriptOperation, ScriptedEngine};
use halbarad_slash_commands::Command;

use crate::commands::{CommandCompletion, usage_action};
use crate::job::JobSlot;

const GLOBALS_SHOW_MAX_LINES: usize = 20;

pub(crate) fn is_background_command(command: Command, args: &str) -> bool {
    match command {
        Command::Scripts => matches!(
            parse_scripts_request(args),
            ScriptsRequest::Load(_) | ScriptsRequest::Reload(_)
        ),
        Command::Globals => matches!(
            parse_globals_request(args),
            GlobalsRequest::Show(_) | GlobalsRequest::Export { .. }
        ),
        _ => false,
    }
}

pub(crate) fn handle_script_command<E>(
    host: &mut ScriptedEngine<E>,
    command: Command,
    args: &str,
    jobs: &mut JobSlot<CommandCompletion>,
) -> Vec<EngineAction> {
    match command {
        Command::Globals => globals_command(host, args, jobs),
        Command::Scripts => scripts_command(host, args, jobs),
        _ => unreachable!("script command handler only receives /scripts and /globals"),
    }
}

pub(crate) fn apply_scripts_preparation<E>(
    host: &mut ScriptedEngine<E>,
    prepared: PreparedScriptOperation,
) -> Vec<EngineAction> {
    host.apply_script_preparation(prepared)
}

pub(crate) struct PreparedGlobalsOperation {
    actions: Vec<EngineAction>,
}

pub(crate) fn apply_globals_preparation(prepared: PreparedGlobalsOperation) -> Vec<EngineAction> {
    prepared.actions
}

enum ScriptsRequest {
    List,
    Load(String),
    Reload(String),
    Usage,
}

fn parse_scripts_request(args: &str) -> ScriptsRequest {
    if args.is_empty() {
        return ScriptsRequest::List;
    }
    let (subcommand, rest) = args
        .split_once(' ')
        .map_or((args, ""), |(subcommand, rest)| (subcommand, rest.trim()));
    match subcommand {
        "load" if !rest.is_empty() => ScriptsRequest::Load(rest.to_owned()),
        "reload" if !rest.is_empty() => ScriptsRequest::Reload(rest.to_owned()),
        _ => ScriptsRequest::Usage,
    }
}

enum GlobalsRequest {
    List,
    Show(String),
    Export { name: String, path: String },
    Clear(String),
    Usage,
}

fn parse_globals_request(args: &str) -> GlobalsRequest {
    if args.is_empty() {
        return GlobalsRequest::Usage;
    }
    let (subcommand, rest) = split_whitespace_token(args);
    match subcommand {
        "list" if rest.is_empty() => GlobalsRequest::List,
        "show" => {
            let (name, extra) = split_whitespace_token(rest);
            if name.is_empty() || !extra.is_empty() {
                GlobalsRequest::Usage
            } else {
                GlobalsRequest::Show(name.to_owned())
            }
        }
        "export" => {
            let (name, path) = split_whitespace_token(rest);
            if name.is_empty() || path.is_empty() {
                GlobalsRequest::Usage
            } else {
                GlobalsRequest::Export {
                    name: name.to_owned(),
                    path: path.to_owned(),
                }
            }
        }
        "clear" => {
            let (name, extra) = split_whitespace_token(rest);
            if name.is_empty() || !extra.is_empty() {
                GlobalsRequest::Usage
            } else {
                GlobalsRequest::Clear(name.to_owned())
            }
        }
        _ => GlobalsRequest::Usage,
    }
}

fn globals_command<E>(
    host: &mut ScriptedEngine<E>,
    args: &str,
    jobs: &mut JobSlot<CommandCompletion>,
) -> Vec<EngineAction> {
    match parse_globals_request(args) {
        GlobalsRequest::Usage => vec![usage_action(Command::Globals)],
        GlobalsRequest::List => globals_list(host),
        GlobalsRequest::Clear(name) => globals_clear(host, &name),
        GlobalsRequest::Show(name) => {
            let snapshot = match host.global_json(&name) {
                Ok(Some(snapshot)) => snapshot,
                Ok(None) => {
                    return vec![EngineAction::Error(format!("global not found: {name}"))];
                }
                Err(error) => {
                    return vec![EngineAction::Error(format!("show failed: {error}"))];
                }
            };
            start_globals_job(jobs, GlobalsOperation::Show { name, snapshot })
        }
        GlobalsRequest::Export { name, path } => {
            let snapshot = match host.global_json(&name) {
                Ok(Some(snapshot)) => snapshot,
                Ok(None) => {
                    return vec![EngineAction::Error(format!("global not found: {name}"))];
                }
                Err(error) => {
                    return vec![EngineAction::Error(format!("export failed: {error}"))];
                }
            };
            start_globals_job(
                jobs,
                GlobalsOperation::Export {
                    name,
                    path,
                    snapshot,
                },
            )
        }
    }
}

enum GlobalsOperation {
    Show {
        name: String,
        snapshot: GlobalSnapshot,
    },
    Export {
        name: String,
        path: String,
        snapshot: GlobalSnapshot,
    },
}

fn start_globals_job(
    jobs: &mut JobSlot<CommandCompletion>,
    operation: GlobalsOperation,
) -> Vec<EngineAction> {
    let work =
        async move { Ok::<_, String>(CommandCompletion::Globals(prepare_globals(operation))) };
    match jobs.try_start("globals operation", work) {
        Ok(()) => Vec::new(),
        Err(error) => vec![EngineAction::Error(error.into_message())],
    }
}

fn prepare_globals(operation: GlobalsOperation) -> PreparedGlobalsOperation {
    let actions = match operation {
        GlobalsOperation::Show { name, snapshot } => globals_show(&name, &snapshot),
        GlobalsOperation::Export {
            name,
            path,
            snapshot,
        } => globals_export(&name, &path, &snapshot),
    };
    PreparedGlobalsOperation { actions }
}

fn globals_list<E>(host: &ScriptedEngine<E>) -> Vec<EngineAction> {
    let names = host.script_global_names();
    if names.is_empty() {
        vec![EngineAction::Notice("no globals".to_owned())]
    } else {
        vec![EngineAction::Notice(format!(
            "globals: {}",
            names.join(", ")
        ))]
    }
}

fn globals_show(name: &str, snapshot: &GlobalSnapshot) -> Vec<EngineAction> {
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

fn globals_clear<E>(host: &ScriptedEngine<E>, name: &str) -> Vec<EngineAction> {
    match host.clear_global(name) {
        Ok(true) => vec![EngineAction::Notice(format!("Cleared {name}"))],
        Ok(false) => vec![EngineAction::Error(format!("global not found: {name}"))],
        Err(error) => vec![EngineAction::Error(format!("clear failed: {error}"))],
    }
}

fn globals_export(name: &str, path: &str, snapshot: &GlobalSnapshot) -> Vec<EngineAction> {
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

fn scripts_command<E>(
    host: &mut ScriptedEngine<E>,
    args: &str,
    jobs: &mut JobSlot<CommandCompletion>,
) -> Vec<EngineAction> {
    match parse_scripts_request(args) {
        ScriptsRequest::List => list_scripts(host),
        ScriptsRequest::Usage => vec![usage_action(Command::Scripts)],
        ScriptsRequest::Load(path) => start_scripts_job(host, jobs, ScriptOperation::Load { path }),
        ScriptsRequest::Reload(path) => {
            start_scripts_job(host, jobs, ScriptOperation::Reload { path })
        }
    }
}

fn start_scripts_job<E>(
    host: &ScriptedEngine<E>,
    jobs: &mut JobSlot<CommandCompletion>,
    operation: ScriptOperation,
) -> Vec<EngineAction> {
    let input = host.script_preparation_input(operation);
    let work = async move { Ok::<_, String>(CommandCompletion::Scripts(input.prepare().await)) };
    match jobs.try_start("script operation", work) {
        Ok(()) => Vec::new(),
        Err(error) => vec![EngineAction::Error(error.into_message())],
    }
}

fn list_scripts<E>(host: &ScriptedEngine<E>) -> Vec<EngineAction> {
    let scripts = host.scripts();
    if scripts.is_empty() {
        return vec![EngineAction::Notice("no scripts loaded".to_owned())];
    }
    scripts
        .into_iter()
        .map(|script| {
            let identity = host.script_identity(&script.path);
            EngineAction::Notice(format!(
                "{identity}  triggers={} aliases={} timers={} gmcp={} gmcp_ready={}",
                script.triggers, script.aliases, script.timers, script.gmcp, script.gmcp_ready,
            ))
        })
        .collect()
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
    use halbarad_script::ScriptedEngine;
    use halbarad_slash_commands::CommandOwner;
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn engine() -> ScriptedEngine<TelnetEngine> {
        ScriptedEngine::new(TelnetEngine::new()).unwrap()
    }

    fn run(engine: &mut ScriptedEngine<TelnetEngine>, line: &str) -> Vec<EngineAction> {
        let (command, args) = Command::parse_for(CommandOwner::App, line).expect("known command");
        let mut jobs = JobSlot::<CommandCompletion>::new();
        let mut actions = handle_script_command(engine, command, args, &mut jobs);
        if jobs.is_busy() {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let completion = runtime
                .block_on(jobs.completion())
                .expect("background command failed");
            match completion {
                CommandCompletion::Scripts(prepared) => {
                    actions.extend(engine.apply_script_preparation(prepared));
                }
                CommandCompletion::Globals(prepared) => {
                    actions.extend(apply_globals_preparation(prepared));
                }
                _ => panic!("unexpected completion"),
            }
        }
        actions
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

    #[test]
    fn load_command_loads_a_file_without_reaching_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(
            &dir,
            "script.luau",
            "trigger_literal('hello', function() print('loaded') end)",
        );

        let mut engine = engine();
        let actions = run(&mut engine, &format!("/scripts load {}", path.display()));
        assert_eq!(
            actions,
            [EngineAction::Notice(format!("Loaded: {}", path.display()))]
        );

        let actions = engine.apply(server_line("hello"));
        assert!(actions.contains(&EngineAction::ScriptOutput("loaded".to_owned())));
    }

    #[test]
    fn scripts_load_emits_immediate_callback_actions_before_lifecycle_notice() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(
            &dir,
            "callback.luau",
            r#"connection.on_connect(function() print("hook") end)"#,
        );

        let mut engine = engine();
        engine.connection_connected();
        let actions = run(&mut engine, &format!("/scripts load {}", path.display()));
        assert_eq!(
            actions,
            [
                EngineAction::ScriptOutput("hook".to_owned()),
                EngineAction::Notice(format!("Loaded: {}", path.display())),
            ]
        );
    }

    #[test]
    fn scripts_reload_command_replaces_registrations() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(
            &dir,
            "script.luau",
            r#"trigger_literal("hello", function() print("old") end)"#,
        );

        let mut engine = engine();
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
        let actions = engine.apply(server_line("hello"));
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

        let mut engine = engine();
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

        let mut engine = engine();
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

        let mut engine = engine();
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

        let mut engine = engine();
        let actions = run(&mut engine, &format!("/scripts reload {}", path.display()));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.starts_with("reload failed:")
        ));

        assert_eq!(
            run(&mut engine, "/scripts load"),
            [usage_action(Command::Scripts)]
        );
        assert_eq!(
            run(&mut engine, "/scripts rebuild extra"),
            [usage_action(Command::Scripts)]
        );
        assert_eq!(
            run(&mut engine, "/scripts bogus"),
            [usage_action(Command::Scripts)]
        );
    }

    #[test]
    fn scripts_load_rejects_duplicate_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(&dir, "script.luau", "x = 1");

        let mut engine = engine();
        run(&mut engine, &format!("/scripts load {}", path.display()));
        let actions = run(&mut engine, &format!("/scripts load {}", path.display()));
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Error(text)] if text.starts_with("load failed:")
        ));
    }

    fn load_globals(engine: &mut ScriptedEngine<TelnetEngine>, source: &str) {
        let dir = tempfile::tempdir().unwrap();
        let path = script_file(&dir, "globals.luau", source);
        engine.load_script(&path).unwrap();
    }

    #[test]
    fn globals_list_show_and_export_json() {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = engine();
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
        let mut engine = engine();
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
            [usage_action(Command::Globals)]
        );
    }

    #[test]
    fn globals_show_and_export_warn_on_json_key_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let export = dir.path().join("collision.json");
        let mut engine = engine();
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
        let mut engine = engine();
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
            [usage_action(Command::Globals)]
        );
        assert_eq!(
            run(&mut engine, "/globals list extra"),
            [usage_action(Command::Globals)]
        );
        assert_eq!(
            run(&mut engine, "/globals show"),
            [usage_action(Command::Globals)]
        );
        assert_eq!(
            run(&mut engine, "/globals export name"),
            [usage_action(Command::Globals)]
        );
    }

    #[test]
    fn globals_serialization_budget_marks_show_and_fails_export() {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = engine();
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

    #[test]
    fn scripts_and_globals_background_jobs_apply_after_completion() {
        let dir = tempfile::tempdir().unwrap();
        let script = script_file(&dir, "job.luau", "marker = 42");
        let mut engine = engine();
        let mut jobs = JobSlot::<CommandCompletion>::new();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();

        let actions = handle_script_command(
            &mut engine,
            Command::Scripts,
            &format!("load {}", script.display()),
            &mut jobs,
        );
        assert!(actions.is_empty());
        assert!(jobs.is_busy());
        assert_eq!(jobs.active_label(), Some("script operation"));
        let completion = runtime.block_on(jobs.completion()).unwrap();
        let CommandCompletion::Scripts(prepared) = completion else {
            panic!("expected script completion");
        };
        assert_eq!(
            engine.apply_script_preparation(prepared),
            [EngineAction::Notice(format!(
                "Loaded: {}",
                script.display()
            ))]
        );
        assert!(!jobs.is_busy());
        assert_eq!(
            engine.global_json("marker").unwrap().unwrap().value,
            serde_json::json!(42)
        );

        let export = dir.path().join("marker.json");
        let actions = handle_script_command(
            &mut engine,
            Command::Globals,
            &format!("export marker {}", export.display()),
            &mut jobs,
        );
        assert!(actions.is_empty());
        assert!(jobs.is_busy());
        assert_eq!(jobs.active_label(), Some("globals operation"));
        let completion = runtime.block_on(jobs.completion()).unwrap();
        let CommandCompletion::Globals(prepared) = completion else {
            panic!("expected globals completion");
        };
        let actions = apply_globals_preparation(prepared);
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.starts_with("Exported marker to ")
        ));
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&export).unwrap()).unwrap();
        assert_eq!(value, serde_json::json!(42));
    }

    #[test]
    fn script_prepare_reads_source_before_apply() {
        let dir = tempfile::tempdir().unwrap();
        let script = script_file(&dir, "prepared.luau", "prepared_marker = 7");
        let mut engine = engine();
        let input = engine.script_preparation_input(ScriptOperation::Load {
            path: script.display().to_string(),
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let prepared = runtime.block_on(input.prepare());
        std::fs::remove_file(&script).unwrap();
        let actions = engine.apply_script_preparation(prepared);
        assert_eq!(
            actions,
            [EngineAction::Notice(format!(
                "Loaded: {}",
                script.display()
            ))]
        );
        assert_eq!(
            engine
                .global_json("prepared_marker")
                .unwrap()
                .unwrap()
                .value,
            serde_json::json!(7)
        );
    }

    #[test]
    fn globals_show_captures_snapshot_before_background_work() {
        let mut engine = engine();
        load_globals(&mut engine, "snapshot_value = 9");
        let mut jobs = JobSlot::<CommandCompletion>::new();
        let actions = handle_script_command(
            &mut engine,
            Command::Globals,
            "show snapshot_value",
            &mut jobs,
        );
        assert!(actions.is_empty());
        assert!(jobs.is_busy());
        assert!(engine.clear_global("snapshot_value").unwrap());

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let completion = runtime.block_on(jobs.completion()).unwrap();
        let CommandCompletion::Globals(prepared) = completion else {
            panic!("expected globals completion");
        };
        let actions = apply_globals_preparation(prepared);
        assert!(matches!(
            actions.as_slice(),
            [EngineAction::Notice(text)] if text.contains("snapshot_value = 9")
        ));
    }
}
