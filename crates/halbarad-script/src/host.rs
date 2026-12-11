use std::cell::RefCell;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use mlua::{Function, Lua, LuaOptions, StdLib, VmState};

use crate::rule::{MatchRule, Matcher};
use crate::{ScriptAction, ScriptEvent};

const MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const CALLBACK_TIME_LIMIT: Duration = Duration::from_millis(100);
const LOAD_TIME_LIMIT: Duration = Duration::from_secs(1);

#[derive(Default)]
struct HostState {
    actions: Vec<ScriptAction>,
    triggers: Vec<MatchRule>,
    aliases: Vec<MatchRule>,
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

struct TimeoutGuard {
    deadline_ms: Arc<AtomicU64>,
}

impl Drop for TimeoutGuard {
    fn drop(&mut self) {
        self.deadline_ms.store(u64::MAX, Ordering::Relaxed);
    }
}

/// One Luau VM and its loaded canonical paths.
pub(crate) struct ScriptHost {
    lua: Lua,
    state: Rc<RefCell<HostState>>,
    loaded: HashSet<PathBuf>,
    started: Instant,
    deadline_ms: Arc<AtomicU64>,
}

impl ScriptHost {
    pub(crate) fn new() -> anyhow::Result<Self> {
        let libs = StdLib::COROUTINE
            | StdLib::TABLE
            | StdLib::STRING
            | StdLib::UTF8
            | StdLib::BIT
            | StdLib::MATH
            | StdLib::BUFFER
            | StdLib::VECTOR;
        let lua = Lua::new_with(libs, LuaOptions::default()).context("create Luau state")?;
        lua.globals()
            .raw_set("require", mlua::Value::Nil)
            .context("disable Luau require")?;
        let memory_limit = lua.used_memory().saturating_add(MEMORY_LIMIT_BYTES);
        lua.set_memory_limit(memory_limit)
            .context("set script memory limit")?;

        let started = Instant::now();
        let deadline_ms = Arc::new(AtomicU64::new(u64::MAX));
        let interrupt_deadline = Arc::clone(&deadline_ms);
        lua.set_interrupt(move |_| {
            let now = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            if now > interrupt_deadline.load(Ordering::Relaxed) {
                Err(mlua::Error::runtime("script time limit exceeded"))
            } else {
                Ok(VmState::Continue)
            }
        });

        let state = Rc::new(RefCell::new(HostState::default()));
        install_api(&lua, &state)?;
        Ok(Self {
            lua,
            state,
            loaded: HashSet::new(),
            started,
            deadline_ms,
        })
    }

    fn timeout(&self, limit: Duration) -> TimeoutGuard {
        let now = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let limit = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
        self.deadline_ms
            .store(now.saturating_add(limit), Ordering::Relaxed);
        TimeoutGuard {
            deadline_ms: Arc::clone(&self.deadline_ms),
        }
    }

    /// Load a script file. The same canonical path can only be loaded once.
    pub(crate) fn load(&mut self, path: impl AsRef<Path>) -> anyhow::Result<()> {
        let path = path.as_ref();
        let canonical = fs::canonicalize(path)
            .with_context(|| format!("resolve script path {}", path.display()))?;
        self.ensure_not_loaded(&canonical)?;
        let source = fs::read_to_string(&canonical)
            .with_context(|| format!("read script {}", canonical.display()))?;
        self.load_source_inner(&canonical, &source)?;
        self.loaded.insert(canonical);
        Ok(())
    }

    /// Load source under a synthetic name. Test-only.
    #[cfg(test)]
    pub(crate) fn load_source(
        &mut self,
        name: impl Into<String>,
        source: &str,
    ) -> anyhow::Result<()> {
        let name = name.into();
        let path = PathBuf::from(&name);
        self.ensure_not_loaded(&path)?;
        self.load_source_inner(&path, source)?;
        self.loaded.insert(path);
        Ok(())
    }

    /// Run one event through the host and drain its actions.
    pub(crate) fn on_event(&mut self, event: &ScriptEvent) -> Vec<ScriptAction> {
        self.state.borrow_mut().actions.clear();
        match event {
            ScriptEvent::Line(text) | ScriptEvent::Prompt(text) => self.run_triggers(text),
            ScriptEvent::Gmcp { module, .. } => self.run_triggers(module),
            ScriptEvent::Tick(now) => self.run_timers(*now),
        }
        std::mem::take(&mut self.state.borrow_mut().actions)
    }

    /// Run the first matching alias. `None` means no alias matched.
    pub(crate) fn on_input(&mut self, line: &str) -> Option<Vec<ScriptAction>> {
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

    fn ensure_not_loaded(&self, path: &Path) -> anyhow::Result<()> {
        if self.loaded.contains(path) {
            bail!("script already loaded: {}", path.display());
        }
        Ok(())
    }

    fn load_source_inner(&mut self, path: &Path, source: &str) -> anyhow::Result<()> {
        let (triggers_len, aliases_len, timers_len, actions_len, next_rule_id) = {
            let state = self.state.borrow();
            (
                state.triggers.len(),
                state.aliases.len(),
                state.timers.len(),
                state.actions.len(),
                state.next_rule_id,
            )
        };
        self.state.borrow_mut().current_source = path.display().to_string();

        let _timeout = self.timeout(LOAD_TIME_LIMIT);
        let result = self
            .lua
            .load(source)
            .set_name(path.display().to_string())
            .exec();

        self.state.borrow_mut().current_source.clear();

        if let Err(error) = result {
            let mut state = self.state.borrow_mut();
            state.triggers.truncate(triggers_len);
            state.aliases.truncate(aliases_len);
            state.timers.truncate(timers_len);
            state.actions.truncate(actions_len);
            state.next_rule_id = next_rule_id;
            return Err(error).with_context(|| format!("load script {}", path.display()));
        }
        Ok(())
    }

    fn run_triggers(&mut self, line: &str) {
        let trigger_matches = {
            let state = self.state.borrow();
            state
                .triggers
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

        for (id, source, callback, captures) in trigger_matches {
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
        let _timeout = self.timeout(CALLBACK_TIME_LIMIT);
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
            let _timeout = self.timeout(CALLBACK_TIME_LIMIT);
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
            let rule = MatchRule {
                id,
                source,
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

    fn line(text: &str) -> ScriptEvent {
        ScriptEvent::Line(text.to_owned())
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

    #[test]
    fn load_timeout_rolls_back_all_registrations() {
        let mut host = ScriptHost::new().unwrap();
        let result = host.load_source(
            "bad.luau",
            r#"
                alias_literal("go", function() echo("alias") end)
                after(0, function() echo("timer") end)
                while true do end
            "#,
        );
        assert!(result.is_err());
        assert_eq!(host.on_input("go"), None);
        assert!(host.on_event(&ScriptEvent::Tick(0)).is_empty());
    }

    #[test]
    fn callback_timeout_does_not_stop_other_triggers() {
        let mut host = ScriptHost::new().unwrap();
        host.load_source(
            "loop.luau",
            r#"
                trigger_literal("go", function() while true do end end)
                trigger_literal("go", function() echo("after") end)
            "#,
        )
        .unwrap();

        assert_eq!(
            host.on_event(&line("go")),
            [ScriptAction::Print("after".to_owned())]
        );
    }

    #[test]
    fn timer_timeout_is_bounded() {
        let mut host = ScriptHost::new().unwrap();
        host.load_source(
            "timer.luau",
            r#"after(0, function() while true do end end)"#,
        )
        .unwrap();

        assert!(host.on_event(&ScriptEvent::Tick(0)).is_empty());
    }

    #[test]
    fn sandbox_excludes_host_capabilities() {
        let mut host = ScriptHost::new().unwrap();
        host.load_source(
            "sandbox.luau",
            r#"
                trigger_literal("sandbox", function()
                    if os ~= nil then echo("os") end
                    if io ~= nil then echo("io") end
                    if package ~= nil then echo("package") end
                    if debug ~= nil then echo("debug") end
                    if require ~= nil then echo("require") end
                end)
            "#,
        )
        .unwrap();

        assert!(host.on_event(&line("sandbox")).is_empty());
    }

    #[test]
    fn memory_limit_is_enforced() {
        let mut host = ScriptHost::new().unwrap();
        let result = host.load_source("memory.luau", r#"string.rep("x", 128 * 1024 * 1024)"#);
        assert!(result.is_err());
    }
}
