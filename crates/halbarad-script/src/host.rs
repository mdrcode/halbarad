use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Context, bail};
use mlua::{Function, Lua, LuaOptions, StdLib};

use crate::rule::{Matcher, Rule};
use crate::{ScriptAction, ScriptEvent};

pub type ScriptLoadError = anyhow::Error;

#[derive(Default)]
struct HostState {
    actions: Vec<ScriptAction>,
    rules: Vec<Rule>,
    aliases: Vec<Rule>,
    timers: Vec<Timer>,
    next_rule_id: u64,
    current_source: String,
    now_ms: u64,
}

#[derive(Clone)]
struct Timer {
    id: u64,
    source: String,
    next_at: u64,
    interval: Option<u64>,
    callback: Function,
}

/// One loaded file and the registrations it created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptUnit {
    path: PathBuf,
    registration_ids: Vec<u64>,
}

impl ScriptUnit {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn registration_ids(&self) -> &[u64] {
        &self.registration_ids
    }
}

/// One Luau VM and its loaded `ScriptUnit`s.
pub struct ScriptHost {
    lua: Lua,
    state: Rc<RefCell<HostState>>,
    units: HashMap<PathBuf, ScriptUnit>,
}

impl ScriptHost {
    pub fn new() -> anyhow::Result<Self> {
        let libs = StdLib::COROUTINE
            | StdLib::TABLE
            | StdLib::STRING
            | StdLib::UTF8
            | StdLib::BIT
            | StdLib::MATH
            | StdLib::BUFFER
            | StdLib::VECTOR;
        let lua = Lua::new_with(libs, LuaOptions::default()).context("create Luau state")?;
        let state = Rc::new(RefCell::new(HostState::default()));
        install_api(&lua, &state)?;
        Ok(Self {
            lua,
            state,
            units: HashMap::new(),
        })
    }

    /// Load a script file. The same canonical path can only be loaded once.
    pub fn load(&mut self, path: impl AsRef<Path>) -> anyhow::Result<()> {
        let path = path.as_ref();
        let canonical = fs::canonicalize(path)
            .with_context(|| format!("resolve script path {}", path.display()))?;
        self.ensure_not_loaded(&canonical)?;
        let source = fs::read_to_string(&canonical)
            .with_context(|| format!("read script {}", canonical.display()))?;
        let first_rule = self.state.borrow().next_rule_id;
        self.load_source_inner(&canonical, &source)?;
        self.record_unit(canonical, first_rule);
        Ok(())
    }

    /// Load source under a synthetic name. Intended for tests and the REPL.
    pub fn load_source(&mut self, name: impl Into<String>, source: &str) -> anyhow::Result<()> {
        let name = name.into();
        let path = PathBuf::from(&name);
        self.ensure_not_loaded(&path)?;
        let first_rule = self.state.borrow().next_rule_id;
        self.load_source_inner(&path, source)?;
        self.record_unit(path, first_rule);
        Ok(())
    }

    /// Run one event through the host and drain its actions.
    pub fn on_event(&mut self, event: &ScriptEvent) -> Vec<ScriptAction> {
        self.state.borrow_mut().actions.clear();
        match event {
            ScriptEvent::Line { plain, .. } | ScriptEvent::Prompt { plain, .. } => {
                self.run_line(plain);
            }
            ScriptEvent::Gmcp { module, .. } => self.run_line(module),
            ScriptEvent::Input(text) => {
                if let Some(actions) = self.on_input(text) {
                    return actions;
                }
            }
            ScriptEvent::Tick(now) => self.run_timers(*now),
        }
        std::mem::take(&mut self.state.borrow_mut().actions)
    }

    /// Run the first matching alias. `None` means no alias matched.
    pub fn on_input(&mut self, line: &str) -> Option<Vec<ScriptAction>> {
        self.state.borrow_mut().actions.clear();
        let matched = {
            let state = self.state.borrow();
            state.aliases.iter().find_map(|alias| {
                let captures = alias.matcher.captures(line)?;
                Some((
                    alias.id,
                    alias.source.clone(),
                    alias.callback.clone(),
                    captures,
                ))
            })
        };
        let (id, source, callback, captures) = matched?;
        self.call_callback(id, &source, &callback, &captures, line);
        Some(std::mem::take(&mut self.state.borrow_mut().actions))
    }

    pub fn units(&self) -> impl Iterator<Item = &ScriptUnit> {
        self.units.values()
    }

    pub fn loaded_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.units.keys()
    }

    fn record_unit(&mut self, path: PathBuf, first_rule: u64) {
        let registration_ids = (first_rule..self.state.borrow().next_rule_id).collect();
        self.units.insert(
            path.clone(),
            ScriptUnit {
                path,
                registration_ids,
            },
        );
    }

    fn ensure_not_loaded(&self, path: &Path) -> anyhow::Result<()> {
        if self.units.contains_key(path) {
            bail!("script already loaded: {}", path.display());
        }
        Ok(())
    }

    fn load_source_inner(&mut self, path: &Path, source: &str) -> anyhow::Result<()> {
        let rules_len = self.state.borrow().rules.len();
        let actions_len = self.state.borrow().actions.len();
        self.state.borrow_mut().current_source = path.display().to_string();

        let result = self
            .lua
            .load(source)
            .set_name(path.display().to_string())
            .exec();

        self.state.borrow_mut().current_source.clear();

        if let Err(error) = result {
            let mut state = self.state.borrow_mut();
            state.rules.truncate(rules_len);
            state.actions.truncate(actions_len);
            return Err(error).with_context(|| format!("load script {}", path.display()));
        }
        Ok(())
    }

    fn run_line(&mut self, line: &str) {
        let matches = {
            let state = self.state.borrow();
            state
                .rules
                .iter()
                .filter_map(|rule| {
                    let captures = rule.matcher.captures(line)?;
                    Some((
                        rule.id,
                        rule.source.clone(),
                        rule.callback.clone(),
                        captures,
                    ))
                })
                .collect::<Vec<_>>()
        };

        for (id, source, callback, captures) in matches {
            self.call_callback(id, &source, &callback, &captures, line);
        }
    }

    fn call_callback(
        &self,
        id: u64,
        source: &str,
        callback: &Function,
        captures: &[String],
        line: &str,
    ) {
        let table = match self.lua.create_table() {
            Ok(table) => table,
            Err(error) => {
                tracing::error!(rule = id, source = %source, %error, "create capture table");
                return;
            }
        };
        for (index, capture) in captures.iter().enumerate() {
            if let Err(error) = table.set(index + 1, capture.clone()) {
                tracing::error!(rule = id, source = %source, %error, "set capture");
            }
        }
        if let Err(error) = callback.call::<()>((table, line.to_owned())) {
            tracing::error!(
                rule = id,
                source = %source,
                %error,
                "script callback failed"
            );
        }
    }

    fn run_timers(&mut self, now: u64) {
        let due = {
            let mut state = self.state.borrow_mut();
            state.now_ms = now;
            let mut due = Vec::new();
            let mut keep = Vec::with_capacity(state.timers.len());
            for timer in state.timers.drain(..) {
                if now < timer.next_at {
                    keep.push(timer);
                    continue;
                }
                due.push(timer.clone());
                if let Some(interval) = timer.interval {
                    let steps = (now - timer.next_at) / interval + 1;
                    let next_at = timer.next_at.saturating_add(interval.saturating_mul(steps));
                    keep.push(Timer { next_at, ..timer });
                }
            }
            state.timers = keep;
            due
        };

        for timer in due {
            if let Err(error) = timer.callback.call::<()>(()) {
                tracing::error!(
                    timer = timer.id,
                    source = %timer.source,
                    %error,
                    "timer callback failed"
                );
            }
        }
    }
}

fn install_api(lua: &Lua, state: &Rc<RefCell<HostState>>) -> anyhow::Result<()> {
    let globals = lua.globals();

    {
        let state = state.clone();
        globals.set(
            "echo",
            lua.create_function(move |_, text: String| {
                state.borrow_mut().actions.push(ScriptAction::Print(text));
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
                    .actions
                    .push(ScriptAction::SendInput(text));
                Ok(())
            })?,
        )?;
    }

    {
        let state = state.clone();
        globals.set(
            "inject",
            lua.create_function(move |_, text: String| {
                state
                    .borrow_mut()
                    .actions
                    .push(ScriptAction::InjectInput(text));
                Ok(())
            })?,
        )?;
    }

    {
        let state = state.clone();
        globals.set(
            "send_gmcp",
            lua.create_function(move |_, text: String| {
                state
                    .borrow_mut()
                    .actions
                    .push(ScriptAction::SendGmcp(text));
                Ok(())
            })?,
        )?;
    }

    install_rule(lua, state, "trigger", false, |pattern| {
        Matcher::regex(pattern).map_err(|error| error.to_string())
    })?;
    install_rule(lua, state, "trigger_literal", false, |pattern| {
        Ok(Matcher::literal(pattern))
    })?;
    install_rule(lua, state, "trigger_glob", false, |pattern| {
        Matcher::glob(pattern).map_err(|error| error.to_string())
    })?;

    install_rule(lua, state, "alias", true, |pattern| {
        Matcher::regex(pattern).map_err(|error| error.to_string())
    })?;
    install_rule(lua, state, "alias_literal", true, |pattern| {
        Ok(Matcher::literal(pattern))
    })?;
    install_rule(lua, state, "alias_glob", true, |pattern| {
        Matcher::glob(pattern).map_err(|error| error.to_string())
    })?;

    install_timer(lua, state, "after", false)?;
    install_timer(lua, state, "every", true)?;

    Ok(())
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
            let source = state.current_source.clone();
            let rule = Rule {
                id,
                source,
                matcher,
                callback,
            };
            if alias {
                state.aliases.push(rule);
            } else {
                state.rules.push(rule);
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
        let id = state.next_rule_id;
        state.next_rule_id += 1;
        let source = state.current_source.clone();
        let interval = repeating.then_some(ms.max(1));
        let next_at = state.now_ms.saturating_add(interval.unwrap_or(ms));
        state.timers.push(Timer {
            id,
            source,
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
    use super::*;
    use crate::OutputId;

    fn line(text: &str) -> ScriptEvent {
        ScriptEvent::Line {
            id: OutputId(1),
            raw: text.to_owned(),
            plain: text.to_owned(),
        }
    }

    #[test]
    fn trigger_captures_and_actions() {
        let mut host = ScriptHost::new().unwrap();
        host.load_source(
            "test.luau",
            r#"
                trigger("^say (\\w+)$", function(matches, line)
                    echo(matches[1])
                    send("look")
                end)
            "#,
        )
        .unwrap();

        let actions = host.on_event(&line("say hi"));
        assert_eq!(
            actions,
            [
                ScriptAction::Print("hi".to_owned()),
                ScriptAction::SendInput("look".to_owned())
            ]
        );

        let unit = host.units().next().unwrap();
        assert_eq!(unit.path(), Path::new("test.luau"));
        assert_eq!(unit.registration_ids(), &[0]);
    }

    #[test]
    fn first_matching_alias_consumes_input() {
        let mut host = ScriptHost::new().unwrap();
        host.load_source(
            "test.luau",
            r#"
                alias("^go (\\w+)$", function(matches, line)
                    echo(matches[1])
                    send(line)
                end)
                alias_literal("go", function() echo("second") end)
            "#,
        )
        .unwrap();

        assert_eq!(
            host.on_input("go north"),
            Some(vec![
                ScriptAction::Print("north".to_owned()),
                ScriptAction::SendInput("go north".to_owned()),
            ])
        );
        assert_eq!(host.on_input("look"), None);
    }

    #[test]
    fn timers_fire_once_and_repeat() {
        let mut host = ScriptHost::new().unwrap();
        host.load_source(
            "test.luau",
            r#"
                after(100, function() echo("once") end)
                every(50, function() echo("tick") end)
            "#,
        )
        .unwrap();

        assert!(host.on_event(&ScriptEvent::Tick(49)).is_empty());
        assert_eq!(
            host.on_event(&ScriptEvent::Tick(50)),
            [ScriptAction::Print("tick".to_owned())]
        );
        assert_eq!(
            host.on_event(&ScriptEvent::Tick(100)),
            [
                ScriptAction::Print("once".to_owned()),
                ScriptAction::Print("tick".to_owned())
            ]
        );
        assert_eq!(
            host.on_event(&ScriptEvent::Tick(150)),
            [ScriptAction::Print("tick".to_owned())]
        );
        assert_eq!(
            host.on_event(&ScriptEvent::Tick(200)),
            [ScriptAction::Print("tick".to_owned())]
        );
    }

    #[test]
    fn all_triggers_run_in_registration_order() {
        let mut host = ScriptHost::new().unwrap();
        host.load_source(
            "test.luau",
            r#"
                trigger_literal("hello", function() echo("first") end)
                trigger_literal("hello", function() echo("second") end)
            "#,
        )
        .unwrap();

        assert_eq!(
            host.on_event(&line("hello")),
            [
                ScriptAction::Print("first".to_owned()),
                ScriptAction::Print("second".to_owned())
            ]
        );
    }

    #[test]
    fn duplicate_source_is_rejected() {
        let mut host = ScriptHost::new().unwrap();
        host.load_source("test.luau", "echo('loaded')").unwrap();
        assert!(host.load_source("test.luau", "echo('again')").is_err());
    }

    #[test]
    fn callback_error_does_not_stop_other_triggers() {
        let mut host = ScriptHost::new().unwrap();
        host.load_source(
            "test.luau",
            r#"
                trigger_literal("hello", function() error("boom") end)
                trigger_literal("hello", function() echo("after") end)
            "#,
        )
        .unwrap();

        assert_eq!(
            host.on_event(&line("hello")),
            [ScriptAction::Print("after".to_owned())]
        );
    }

    #[test]
    fn load_file_and_reject_duplicate_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            "trigger_literal('hello', function() echo('file') end)",
        )
        .unwrap();

        let mut host = ScriptHost::new().unwrap();
        host.load(&path).unwrap();
        assert!(host.load(&path).is_err());
        assert_eq!(
            host.on_event(&line("hello")),
            [ScriptAction::Print("file".to_owned())]
        );
    }
}
