use std::cell::RefCell;
use std::rc::Rc;

use anyhow::Context;
use halbarad_engine::CompletionHint;
use mlua::{Function, Lua, Table, Value};

use super::gmcp::validate_gmcp_module;
use super::json::json_null_keys;
use super::{CallbackContext, GmcpCallback, HostState, MAX_TIMERS, ScriptCallback, Timer};
use crate::ScriptAction;
use crate::mutation_api::parse_annotation;
use crate::rule::{MatchRule, Matcher};

fn install_gmcp_api(lua: &Lua, context: CallbackContext, gmcp: &Table) -> anyhow::Result<()> {
    {
        let state = context.state.clone();
        gmcp.set(
            "receive",
            lua.create_function(move |_, (module, callback): (String, Function)| {
                let mut state = state.borrow_mut();
                let callback = ScriptCallback::from_state(callback, &state);
                state.gmcp_callbacks.push(GmcpCallback { module, callback });
                Ok(())
            })?,
        )?;
    }

    {
        let context = context.clone();
        gmcp.set(
            "on_ready",
            lua.create_function(move |_, callback: Function| {
                let (callback, ready) = {
                    let mut state = context.state.borrow_mut();
                    let callback = ScriptCallback::from_state(callback, &state);
                    let ready = state.gmcp_ready;
                    state.gmcp_ready_callbacks.push(callback.clone());
                    (callback, ready)
                };
                if ready {
                    callback.call_with_timeout(&context, (), "gmcp ready callback");
                }
                Ok(())
            })?,
        )?;
    }

    {
        let state = context.state.clone();
        gmcp.set(
            "is_ready",
            lua.create_function(move |_, _: Value| Ok(state.borrow().gmcp_ready))?,
        )?;
    }

    {
        let state = context.state.clone();
        gmcp.set(
            "register",
            lua.create_function(move |_, module: String| {
                validate_gmcp_module(&module)?;
                let mut state = state.borrow_mut();
                let script_generation = state.current_script_generation.unwrap_or_default();
                state
                    .gmcp_desired
                    .entry(script_generation)
                    .or_default()
                    .insert(module);
                state.gmcp_supports_dirty = true;
                Ok(())
            })?,
        )?;
    }

    {
        let state = context.state.clone();
        gmcp.set(
            "unregister",
            lua.create_function(move |_, module: String| {
                validate_gmcp_module(&module)?;
                let mut state = state.borrow_mut();
                let script_generation = state.current_script_generation.unwrap_or_default();
                let remove_owner = match state.gmcp_desired.get_mut(&script_generation) {
                    Some(modules) => {
                        modules.remove(&module);
                        modules.is_empty()
                    }
                    None => false,
                };
                if remove_owner {
                    state.gmcp_desired.remove(&script_generation);
                }
                state.gmcp_supports_dirty = true;
                Ok(())
            })?,
        )?;
    }

    {
        let state = context.state.clone();
        gmcp.set(
            "get_raw",
            lua.create_function(move |_, module: String| {
                Ok(state.borrow().gmcp_raw.get(&module).cloned())
            })?,
        )?;
    }

    {
        gmcp.set(
            "null_keys",
            lua.create_function(|lua, value: Value| {
                let keys = lua.create_table()?;
                if let Value::Table(table) = value {
                    for (index, key) in json_null_keys(&table).into_iter().enumerate() {
                        keys.raw_set(index + 1, key)?;
                    }
                }
                Ok(keys)
            })?,
        )?;
    }

    Ok(())
}

pub(super) fn install_connection_api(
    lua: &Lua,
    context: CallbackContext,
    connection: &Table,
) -> anyhow::Result<()> {
    {
        let state = context.state.clone();
        connection.set(
            "is_connected",
            lua.create_function(move |_, _: Value| Ok(state.borrow().connection_connected))?,
        )?;
    }

    {
        let context = context.clone();
        connection.set(
            "on_connect",
            lua.create_function(move |_, callback: Function| {
                let (callback, connected) = {
                    let mut state = context.state.borrow_mut();
                    let callback = ScriptCallback::from_state(callback, &state);
                    let connected = state.connection_connected;
                    state.connection_connect_callbacks.push(callback.clone());
                    (callback, connected)
                };
                if connected {
                    callback.call_with_timeout(&context, (), "connection connect callback");
                }
                Ok(())
            })?,
        )?;
    }

    {
        let state = context.state.clone();
        connection.set(
            "on_disconnect",
            lua.create_function(move |_, callback: Function| {
                let mut state = state.borrow_mut();
                let callback = ScriptCallback::from_state(callback, &state);
                state.connection_disconnect_callbacks.push(callback);
                Ok(())
            })?,
        )?;
    }

    Ok(())
}

pub(super) fn install_context_api(
    lua: &Lua,
    context: CallbackContext,
    api: &Table,
) -> anyhow::Result<()> {
    {
        let state = context.state.clone();
        api.set(
            "set_character",
            lua.create_function(move |_, name: String| {
                let name = name.trim();
                if name.is_empty() || name.chars().any(char::is_control) {
                    return Err(mlua::Error::RuntimeError(
                        "character name must be a non-empty single line".to_owned(),
                    ));
                }
                state
                    .borrow_mut()
                    .push_action(ScriptAction::SetCharacter(name.to_owned()));
                Ok(())
            })?,
        )?;
    }
    {
        let state = context.state.clone();
        api.set(
            "clear_character",
            lua.create_function(move |_, _: Value| {
                state.borrow_mut().push_action(ScriptAction::ClearCharacter);
                Ok(())
            })?,
        )?;
    }
    {
        let state = context.state.clone();
        api.set(
            "annotate",
            lua.create_function(move |_, table: Table| {
                let annotation = parse_annotation(&table)?;
                let mut state = state.borrow_mut();
                let script_generation = state.current_script_generation.unwrap_or_default();
                state.set_context_annotation(annotation, script_generation);
                Ok(())
            })?,
        )?;
    }
    {
        let state = context.state.clone();
        api.set(
            "clear_annotation",
            lua.create_function(move |_, kind: String| {
                if kind.trim().is_empty() {
                    return Err(mlua::Error::RuntimeError(
                        "annotation kind must not be empty".to_owned(),
                    ));
                }
                state.borrow_mut().clear_context_annotation(&kind);
                Ok(())
            })?,
        )?;
    }
    Ok(())
}

pub(super) fn install_api(lua: &Lua, context: CallbackContext, gmcp: &Table) -> anyhow::Result<()> {
    let globals = lua.globals();
    let state = context.state.clone();
    install_gmcp_api(lua, context, gmcp)?;
    install_completions_api(lua, &state)?;

    {
        let state = state.clone();
        globals.set(
            "print",
            lua.create_function(move |_, text: String| {
                state.borrow_mut().push_action(ScriptAction::Print(text));
                Ok(())
            })?,
        )?;
    }

    {
        let state = state.clone();
        globals.set(
            "script_banner",
            lua.create_function(move |_, text: String| {
                let mut state = state.borrow_mut();
                if state.current_script_generation.is_none() {
                    return Err(mlua::Error::RuntimeError(
                        "script_banner may only be called while loading a script".to_owned(),
                    ));
                }
                let text = text.trim();
                if text.is_empty() {
                    state.script_banner = None;
                    return Ok(());
                }
                if text.contains('\n') || text.contains('\r') {
                    return Err(mlua::Error::RuntimeError(
                        "script_banner must be a single line".to_owned(),
                    ));
                }
                state.script_banner = Some(text.to_owned());
                Ok(())
            })?,
        )?;
    }

    {
        let state = state.clone();
        globals.set(
            "send",
            lua.create_function(move |_, text: String| {
                state
                    .borrow_mut()
                    .push_action(ScriptAction::SendInput(text));
                Ok(())
            })?,
        )?;
    }

    {
        let state = state.clone();
        globals.set(
            "send_gmcp",
            lua.create_function(move |_, text: String| {
                state.borrow_mut().push_action(ScriptAction::SendGmcp(text));
                Ok(())
            })?,
        )?;
    }

    {
        let state = state.clone();
        globals.set(
            "notify",
            lua.create_function(move |_, args: mlua::Variadic<String>| {
                let (title, body) = match args.len() {
                    1 => (None, args[0].clone()),
                    2 => (Some(args[0].clone()), args[1].clone()),
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "notify expects message or title, message".to_owned(),
                        ));
                    }
                };
                state
                    .borrow_mut()
                    .push_action(ScriptAction::Notify { title, body });
                Ok(())
            })?,
        )?;
    }

    install_rule(lua, &state, "trigger", false, |pattern| {
        Matcher::regex(pattern).map_err(|error| error.to_string())
    })?;
    install_rule(lua, &state, "trigger_literal", false, |pattern| {
        Ok(Matcher::literal(pattern))
    })?;
    install_rule(lua, &state, "trigger_glob", false, |pattern| {
        Matcher::glob(pattern).map_err(|error| error.to_string())
    })?;

    install_rule(lua, &state, "alias", true, |pattern| {
        Matcher::regex(pattern).map_err(|error| error.to_string())
    })?;
    install_rule(lua, &state, "alias_literal", true, |pattern| {
        Ok(Matcher::literal(pattern))
    })?;
    install_rule(lua, &state, "alias_glob", true, |pattern| {
        Matcher::glob(pattern).map_err(|error| error.to_string())
    })?;

    install_timer(lua, &state, "after", false)?;
    install_timer(lua, &state, "every", true)?;

    Ok(())
}

fn install_completions_api(lua: &Lua, state: &Rc<RefCell<HostState>>) -> anyhow::Result<()> {
    let completions = lua.create_table().context("create completions table")?;
    let state = Rc::clone(state);
    completions
        .set(
            "replace_hints",
            lua.create_function(move |_, hints: Table| {
                let hints = parse_completion_hints(&hints)?;
                state
                    .borrow_mut()
                    .push_action(ScriptAction::ReplaceHints(hints));
                Ok(())
            })?,
        )
        .context("install completions.replace_hints")?;
    lua.globals()
        .set("completions", completions)
        .context("install completions table")?;
    Ok(())
}

fn parse_completion_hints(table: &Table) -> mlua::Result<Vec<CompletionHint>> {
    let mut hints = Vec::new();
    for value in sequence_values(
        table,
        "completions.replace_hints expects an array of hint tables",
    )? {
        let Value::Table(hint) = value else {
            return Err(mlua::Error::RuntimeError(
                "completion hint entries must be tables".to_owned(),
            ));
        };
        let text = match hint.raw_get::<Value>("text")? {
            Value::String(text) => text
                .to_str()
                .map_err(|_| {
                    mlua::Error::RuntimeError("completion hint text must be valid UTF-8".to_owned())
                })?
                .to_owned(),
            _ => {
                return Err(mlua::Error::RuntimeError(
                    "completion hint text must be a string".to_owned(),
                ));
            }
        };
        let commands = match hint.raw_get::<Value>("commands")? {
            Value::Nil => Vec::new(),
            Value::Table(commands) => parse_command_list(&commands)?,
            _ => {
                return Err(mlua::Error::RuntimeError(
                    "completion hint commands must be an array of strings".to_owned(),
                ));
            }
        };
        if text.is_empty() {
            continue;
        }
        if text.chars().any(char::is_whitespace) {
            tracing::warn!(
                token = %text,
                "ignoring completion hint containing whitespace"
            );
            continue;
        }
        hints.push(CompletionHint { text, commands });
    }
    Ok(hints)
}

fn parse_command_list(table: &Table) -> mlua::Result<Vec<String>> {
    let mut commands = Vec::new();
    for value in sequence_values(table, "completion hint commands")? {
        match value {
            Value::String(command) => {
                commands.push(
                    command
                        .to_str()
                        .map_err(|_| {
                            mlua::Error::RuntimeError(
                                "completion hint commands must be valid UTF-8".to_owned(),
                            )
                        })?
                        .to_owned(),
                );
            }
            _ => {
                return Err(mlua::Error::RuntimeError(
                    "completion hint commands must be strings".to_owned(),
                ));
            }
        }
    }
    Ok(commands)
}

fn sequence_values(table: &Table, context: &str) -> mlua::Result<Vec<Value>> {
    let len = table.raw_len();
    for entry in table.pairs::<Value, Value>() {
        let (key, _) = entry?;
        let valid = match key {
            Value::Integer(index) => {
                index >= 1 && usize::try_from(index).is_ok_and(|index| index <= len)
            }
            Value::Number(number) => number >= 1.0 && number.fract() == 0.0 && number <= len as f64,
            _ => false,
        };
        if !valid {
            return Err(mlua::Error::RuntimeError(format!(
                "{context} must be an array"
            )));
        }
    }
    let mut values = Vec::with_capacity(len);
    for index in 1..=len {
        values.push(table.raw_get::<Value>(index)?);
    }
    Ok(values)
}

fn install_rule(
    lua: &Lua,
    state: &Rc<RefCell<HostState>>,
    name: &'static str,
    alias: bool,
    compile: impl Fn(&str) -> Result<Matcher, String> + 'static,
) -> anyhow::Result<()> {
    let state = state.clone();
    let function = lua.create_function(
        move |_, (pattern, callback): (String, Function)| -> mlua::Result<u64> {
            let matcher =
                compile(&pattern).map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
            let mut state = state.borrow_mut();
            let id = state.next_rule_id;
            state.next_rule_id += 1;
            let callback = ScriptCallback::from_state(callback, &state);
            let rule = MatchRule {
                id,
                matcher,
                callback,
            };
            if alias {
                state.aliases.push(rule);
            } else {
                state.triggers.push(rule);
            }
            Ok(id)
        },
    )?;
    lua.globals().set(name, function)?;
    Ok(())
}

fn install_timer(
    lua: &Lua,
    state: &Rc<RefCell<HostState>>,
    name: &'static str,
    repeating: bool,
) -> anyhow::Result<()> {
    let state = state.clone();
    let function = lua.create_function(move |_, (ms, callback): (u64, Function)| {
        let mut state = state.borrow_mut();
        if state.timers.len() >= MAX_TIMERS {
            return Err(mlua::Error::RuntimeError("timer limit reached".to_owned()));
        }
        let id = state.next_rule_id;
        state.next_rule_id += 1;
        let callback = ScriptCallback::from_state(callback, &state);
        let interval = repeating.then_some(ms.max(1));
        let next_at = state.now_ms.saturating_add(interval.unwrap_or(ms));
        state.timers.push(Timer {
            next_at,
            interval,
            callback,
        });
        Ok(id)
    })?;
    lua.globals().set(name, function)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use halbarad_engine::CompletionHint;
    use halbarad_transcript::{Annotation, AnnotationNumber, AnnotationValue};

    use crate::host::ScriptHost;
    use crate::{ScriptAction, ScriptEvent};

    fn on_line(host: &mut ScriptHost, text: &str) -> Vec<ScriptAction> {
        host.on_line(text, false).0
    }

    #[test]
    fn timer_limit_is_enforced() {
        let mut host = ScriptHost::new(0).unwrap();
        let result = host.load_source(
            "timers.luau",
            r#"for i = 1, 1025 do after(0, function() end) end"#,
        );
        assert!(result.is_err());
        assert!(host.on_event(&ScriptEvent::Tick(0)).is_empty());
    }

    #[test]
    fn context_api_emits_character_actions() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "context.luau",
            r#"
                trigger_literal("set", function() context.set_character(" Helfric ") end)
                trigger_literal("clear", function() context.clear_character() end)
            "#,
        )
        .unwrap();

        assert_eq!(
            host.on_line("set", false).0,
            [ScriptAction::SetCharacter("Helfric".to_owned())]
        );
        assert_eq!(
            host.on_line("clear", false).0,
            [ScriptAction::ClearCharacter]
        );
    }

    #[test]
    fn context_annotations_publish_replace_and_clear() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "context.luau",
            r#"
                trigger_literal("enter", function()
                    context.annotate({ kind = "mume.room_id", value = 123 })
                end)
                trigger_literal("clear", function()
                    context.clear_annotation("mume.room_id")
                end)
            "#,
        )
        .unwrap();
        let annotation = Annotation {
            kind: "mume.room_id".to_owned(),
            text: None,
            value: Some(AnnotationValue::Number(AnnotationNumber::from_i64(123))),
            render: None,
        };

        assert_eq!(
            on_line(&mut host, "enter"),
            [ScriptAction::SetContextAnnotation(annotation)]
        );
        assert_eq!(
            on_line(&mut host, "clear"),
            [ScriptAction::ClearContextAnnotation(
                "mume.room_id".to_owned()
            )]
        );
        assert!(on_line(&mut host, "clear").is_empty());
    }

    #[test]
    fn context_annotations_replace_on_reload_and_clear_when_removed() {
        let mut host = ScriptHost::new(0).unwrap();
        let path = PathBuf::from("context.luau");
        host.load_source(
            "context.luau",
            r#"context.annotate({ kind = "mume.room_id", value = 1 })"#,
        )
        .unwrap();
        let annotation = |value| Annotation {
            kind: "mume.room_id".to_owned(),
            text: None,
            value: Some(AnnotationValue::Number(AnnotationNumber::from_i64(value))),
            render: None,
        };
        assert_eq!(
            host.take_actions(),
            [ScriptAction::SetContextAnnotation(annotation(1))]
        );

        host.reload_prepared(
            path.clone(),
            r#"context.annotate({ kind = "mume.room_id", value = 2 })"#.to_owned(),
        )
        .unwrap();
        assert_eq!(
            host.take_actions(),
            [ScriptAction::SetContextAnnotation(annotation(2))]
        );

        assert!(
            host.reload_prepared(path.clone(), "function (".to_owned())
                .is_err()
        );
        assert!(host.take_actions().is_empty());

        host.reload_prepared(path, "-- no annotations".to_owned())
            .unwrap();
        assert_eq!(
            host.take_actions(),
            [ScriptAction::ClearContextAnnotation(
                "mume.room_id".to_owned()
            )]
        );
    }

    #[test]
    fn disconnect_clears_remaining_context_annotations() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "context.luau",
            r#"context.annotate({ kind = "mume.room_id", value = 123 })"#,
        )
        .unwrap();
        assert_eq!(host.take_actions().len(), 1);
        host.set_connection_connected(true);

        assert_eq!(
            host.disconnect_connection(),
            [ScriptAction::ClearContextAnnotations]
        );
    }

    #[test]
    fn context_annotation_rejects_invalid_annotation_and_kind() {
        let mut host = ScriptHost::new(0).unwrap();
        assert!(
            host.load_source("no-kind.luau", r#"context.annotate({})"#)
                .is_err()
        );
        assert!(
            host.load_source("blank-kind.luau", r#"context.clear_annotation("  ")"#)
                .is_err()
        );
    }

    #[test]
    fn context_set_character_rejects_blank_and_multiline_names() {
        let mut host = ScriptHost::new(0).unwrap();
        assert!(
            host.load_source("blank.luau", r#"context.set_character("  ")"#)
                .is_err()
        );
        assert!(
            host.load_source("multiline.luau", "context.set_character(\"a\\nb\")")
                .is_err()
        );
    }

    #[test]
    fn notify_queues_one_or_two_argument_notifications() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source("notify.luau", r#"notify("body"); notify("title", "body2")"#)
            .unwrap();

        assert_eq!(
            host.take_actions(),
            [
                ScriptAction::Notify {
                    title: None,
                    body: "body".to_owned(),
                },
                ScriptAction::Notify {
                    title: Some("title".to_owned()),
                    body: "body2".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn notify_requires_one_or_two_arguments() {
        let mut host = ScriptHost::new(0).unwrap();
        assert!(host.load_source("notify-empty.luau", "notify()").is_err());
        assert!(
            host.load_source("notify-many.luau", r#"notify("a", "b", "c")"#)
                .is_err()
        );
    }

    #[test]
    fn completions_replace_hints_emits_snapshots() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "hints.luau",
            r#"
                trigger_literal("go", function()
                    completions.replace_hints({
                        { text = "hiddensla", commands = { "open", "op" } },
                        { text = "Ithilien" },
                    })
                end)
                trigger_literal("clear", function()
                    completions.replace_hints({})
                end)
            "#,
        )
        .unwrap();

        assert_eq!(
            on_line(&mut host, "go"),
            vec![ScriptAction::ReplaceHints(vec![
                CompletionHint {
                    text: "hiddensla".to_owned(),
                    commands: vec!["open".to_owned(), "op".to_owned()],
                },
                CompletionHint {
                    text: "Ithilien".to_owned(),
                    commands: Vec::new(),
                },
            ])]
        );
        assert_eq!(
            on_line(&mut host, "clear"),
            vec![ScriptAction::ReplaceHints(Vec::new())]
        );
    }

    #[test]
    fn completions_replace_hints_ignores_empty_and_whitespace_entries() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "hints-whitespace.luau",
            r#"
                trigger_literal("go", function()
                    completions.replace_hints({
                        { text = "" },
                        { text = "bad token" },
                        { text = "good" },
                    })
                end)
            "#,
        )
        .unwrap();

        assert_eq!(
            on_line(&mut host, "go"),
            vec![ScriptAction::ReplaceHints(vec![CompletionHint {
                text: "good".to_owned(),
                commands: Vec::new(),
            }])]
        );
    }

    #[test]
    fn malformed_completion_hints_raise_script_errors_without_stopping_host() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "hints-malformed.luau",
            r#"
                trigger_literal("bad-text", function()
                    completions.replace_hints({ { text = 42 } })
                end)
                trigger_literal("bad-commands", function()
                    completions.replace_hints({ { text = "good", commands = "open" } })
                end)
                trigger_literal("ok", function()
                    print("alive")
                end)
            "#,
        )
        .unwrap();

        let actions = on_line(&mut host, "bad-text");
        assert!(matches!(
            actions.as_slice(),
            [ScriptAction::Error(text)]
                if text.starts_with("script callback failed: hints-malformed.luau:")
        ));
        let actions = on_line(&mut host, "bad-commands");
        assert!(matches!(
            actions.as_slice(),
            [ScriptAction::Error(text)]
                if text.starts_with("script callback failed: hints-malformed.luau:")
        ));
        assert_eq!(
            on_line(&mut host, "ok"),
            vec![ScriptAction::Print("alive".to_owned())]
        );
    }
}
