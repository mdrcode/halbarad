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
    next_rule_id: u64,
    current_source: String,
}

/// One loaded file and the rules it registered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptUnit {
    path: PathBuf,
    rule_ids: Vec<u64>,
}

impl ScriptUnit {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn rule_ids(&self) -> &[u64] {
        &self.rule_ids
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

    /// Run one event through all registered rules and drain their actions.
    pub fn on_event(&mut self, event: &ScriptEvent) -> Vec<ScriptAction> {
        self.state.borrow_mut().actions.clear();
        match event {
            ScriptEvent::Line { plain, .. } | ScriptEvent::Prompt { plain, .. } => {
                self.run_line(plain);
            }
            ScriptEvent::Gmcp { module, .. } => self.run_line(module),
            ScriptEvent::Input(_) | ScriptEvent::Tick(_) => {}
        }
        std::mem::take(&mut self.state.borrow_mut().actions)
    }

    pub fn units(&self) -> impl Iterator<Item = &ScriptUnit> {
        self.units.values()
    }

    pub fn loaded_paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.units.keys()
    }

    fn record_unit(&mut self, path: PathBuf, first_rule: u64) {
        let rule_ids = (first_rule..self.state.borrow().next_rule_id).collect();
        self.units
            .insert(path.clone(), ScriptUnit { path, rule_ids });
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
            let table = match self.lua.create_table() {
                Ok(table) => table,
                Err(error) => {
                    tracing::error!(rule = id, source = %source, %error, "create capture table");
                    continue;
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

    install_trigger(lua, state, "trigger", |pattern| {
        Matcher::regex(pattern).map_err(|error| error.to_string())
    })?;
    install_trigger(lua, state, "trigger_literal", |pattern| {
        Ok(Matcher::literal(pattern))
    })?;
    install_trigger(lua, state, "trigger_glob", |pattern| {
        Matcher::glob(pattern).map_err(|error| error.to_string())
    })?;

    Ok(())
}

fn install_trigger(
    lua: &Lua,
    state: &Rc<RefCell<HostState>>,
    name: &'static str,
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
            state.rules.push(Rule {
                id,
                source,
                matcher,
                callback,
            });
            Ok(id)
        },
    )?;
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
        assert_eq!(unit.rule_ids(), &[0]);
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
