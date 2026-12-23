use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use halbarad_connection::telnet::gmcp as gmcp_protocol;
use halbarad_engine::CompletionHint;
use mlua::{Function, Lua, LuaOptions, StdLib, Table, Value, VmState};
use serde_json::Value as JsonValue;

use crate::line::LineMutation;
use crate::mutation_api::LineMutationHandle;
use crate::rule::{MatchRule, Matcher};
use crate::{ScriptAction, ScriptEvent};

const MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const CALLBACK_TIME_LIMIT: Duration = Duration::from_millis(100);
const LOAD_TIME_LIMIT: Duration = Duration::from_secs(1);
const GMCP_JSON_MAX_BYTES: usize = 1024 * 1024;
const GMCP_JSON_MAX_DEPTH: usize = 64;
const GMCP_RESERVED_KEYS: &[&str] = &[
    "receive",
    "on_ready",
    "is_ready",
    "get_raw",
    "register",
    "unregister",
];
const MAX_TIMERS: usize = 1024;
const MAX_TIMER_CALLBACKS_PER_TICK: usize = 256;
const TIMER_TICK_BUDGET: Duration = Duration::from_millis(100);
const GLOBALS_JSON_MAX_DEPTH: usize = 64;
const GLOBALS_JSON_MAX_VALUES: usize = 10_000;
const GLOBALS_JSON_MAX_STRING_BYTES: usize = 2 * 1024 * 1024;
const GLOBALS_JSON_TRUNCATED: &str = "<truncated>";

#[derive(Clone)]
pub(crate) struct ScriptCallback {
    function: Function,
    script_generation: u64,
    source: String,
}

impl ScriptCallback {
    fn from_state(function: Function, state: &HostState) -> Self {
        Self {
            function,
            script_generation: state.current_script_generation.unwrap_or_default(),
            source: state.current_source.clone(),
        }
    }

    fn call_with_timeout(
        &self,
        context: &CallbackContext,
        args: impl mlua::IntoLuaMulti,
        label: &str,
    ) {
        let _callback = context.enter_callback();
        let result = {
            let _timeout = context.timeout(CALLBACK_TIME_LIMIT);
            let _scope = context.enter_script(self.script_generation, &self.source);
            self.function.call::<()>(args)
        };
        if let Err(error) = result {
            tracing::error!(
                source = %self.source,
                %error,
                label = %label,
                "script callback failed"
            );
            context
                .state
                .borrow_mut()
                .push_action(ScriptAction::Error(format!(
                    "{label} failed: {}: {error}",
                    self.source
                )));
        }
    }
}

#[derive(Clone)]
struct GmcpCallback {
    module: String,
    callback: ScriptCallback,
}

#[derive(Default)]
struct HostState {
    actions: Vec<ScriptAction>,
    callback_actions: Vec<ScriptAction>,
    callback_depth: usize,
    capture_callback_actions: bool,
    triggers: Vec<MatchRule>,
    aliases: Vec<MatchRule>,
    timers: Vec<Timer>,
    gmcp_callbacks: Vec<GmcpCallback>,
    gmcp_ready_callbacks: Vec<ScriptCallback>,
    connection_connected: bool,
    connection_connect_callbacks: Vec<ScriptCallback>,
    connection_disconnect_callbacks: Vec<ScriptCallback>,
    gmcp_baseline: BTreeSet<String>,
    gmcp_baseline_specs: Vec<String>,
    gmcp_desired: BTreeMap<u64, BTreeSet<String>>,
    gmcp_supports_dirty: bool,
    gmcp_advertised_specs: Option<Vec<String>>,
    gmcp_ready: bool,
    gmcp_raw: HashMap<String, String>,
    next_rule_id: u64,
    current_script_generation: Option<u64>,
    current_source: String,
    script_banner: Option<String>,
    now_ms: u64,
}

impl HostState {
    fn push_action(&mut self, action: ScriptAction) {
        if self.capture_callback_actions && self.callback_depth > 0 {
            self.callback_actions.push(action);
        } else {
            self.actions.push(action);
        }
    }

    fn clear_actions(&mut self) {
        self.actions.clear();
        self.callback_actions.clear();
    }
}

#[derive(Clone)]
struct Timer {
    next_at: u64,
    interval: Option<u64>,
    callback: ScriptCallback,
}

#[derive(Clone, Debug)]
pub(crate) struct GlobalJson {
    pub(crate) value: JsonValue,
    pub(crate) truncated: bool,
    pub(crate) key_collision: bool,
}

#[derive(Clone, Debug)]
struct ScriptRecord {
    path: PathBuf,
    script_generation: u64,
    banner: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScriptSummary {
    pub(crate) path: PathBuf,
    pub(crate) triggers: usize,
    pub(crate) aliases: usize,
    pub(crate) timers: usize,
    pub(crate) gmcp: usize,
    pub(crate) gmcp_ready: usize,
}

struct TimeoutGuard {
    deadline_ms: Arc<AtomicU64>,
    previous_deadline_ms: u64,
}

impl Drop for TimeoutGuard {
    fn drop(&mut self) {
        self.deadline_ms
            .store(self.previous_deadline_ms, Ordering::Relaxed);
    }
}

struct ScriptScopeGuard {
    state: Rc<RefCell<HostState>>,
    previous_source: String,
    previous_generation: Option<u64>,
}

impl Drop for ScriptScopeGuard {
    fn drop(&mut self) {
        let mut state = self.state.borrow_mut();
        state.current_source = std::mem::take(&mut self.previous_source);
        state.current_script_generation = self.previous_generation;
    }
}

struct CallbackDepthGuard {
    state: Rc<RefCell<HostState>>,
}

impl Drop for CallbackDepthGuard {
    fn drop(&mut self) {
        let mut state = self.state.borrow_mut();
        state.callback_depth = state.callback_depth.saturating_sub(1);
    }
}

pub(crate) struct CallbackActionCaptureGuard {
    state: Rc<RefCell<HostState>>,
    previous: bool,
}

impl Drop for CallbackActionCaptureGuard {
    fn drop(&mut self) {
        self.state.borrow_mut().capture_callback_actions = self.previous;
    }
}

#[derive(Clone)]
struct CallbackContext {
    state: Rc<RefCell<HostState>>,
    started: Instant,
    deadline_ms: Arc<AtomicU64>,
}

impl CallbackContext {
    fn timeout(&self, limit: Duration) -> TimeoutGuard {
        let now = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let limit = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
        let deadline_ms = now.saturating_add(limit);
        let previous_deadline_ms = self.deadline_ms.fetch_min(deadline_ms, Ordering::Relaxed);
        TimeoutGuard {
            deadline_ms: Arc::clone(&self.deadline_ms),
            previous_deadline_ms,
        }
    }

    fn enter_script(&self, script_generation: u64, source: &str) -> ScriptScopeGuard {
        let mut state = self.state.borrow_mut();
        let previous_source = std::mem::replace(&mut state.current_source, source.to_owned());
        let previous_generation = state.current_script_generation.replace(script_generation);
        drop(state);
        ScriptScopeGuard {
            state: Rc::clone(&self.state),
            previous_source,
            previous_generation,
        }
    }

    fn enter_callback(&self) -> CallbackDepthGuard {
        self.state.borrow_mut().callback_depth += 1;
        CallbackDepthGuard {
            state: Rc::clone(&self.state),
        }
    }
}

/// One Luau VM and its loaded canonical paths.
pub(crate) struct ScriptHost {
    lua: Lua,
    state: Rc<RefCell<HostState>>,
    loaded: HashMap<PathBuf, ScriptRecord>,
    load_order: Vec<PathBuf>,
    baseline_globals: BTreeSet<String>,
    next_script_generation: u64,
    gmcp: Table,
    started: Instant,
    deadline_ms: Arc<AtomicU64>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct GmcpSnapshot {
    pub(crate) ready: bool,
    pub(crate) raw: HashMap<String, String>,
}

impl ScriptHost {
    pub(crate) fn new(now_ms: u64) -> anyhow::Result<Self> {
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
        {
            let mut state = state.borrow_mut();
            state.now_ms = now_ms;
            state.gmcp_baseline = default_gmcp_baseline_names();
            state.gmcp_baseline_specs = default_gmcp_baseline_specs();
        }
        let callback_context = CallbackContext {
            state: Rc::clone(&state),
            started,
            deadline_ms: Arc::clone(&deadline_ms),
        };
        let gmcp = lua.create_table().context("create gmcp table")?;
        lua.globals()
            .set("gmcp", &gmcp)
            .context("install gmcp table")?;
        let connection = lua.create_table().context("create connection table")?;
        lua.globals()
            .set("connection", &connection)
            .context("install connection table")?;
        install_api(&lua, callback_context.clone(), &gmcp)?;
        install_connection_api(&lua, callback_context, &connection)?;
        let baseline_globals = snapshot_global_names(&lua);
        Ok(Self {
            lua,
            state,
            loaded: HashMap::new(),
            load_order: Vec::new(),
            baseline_globals,
            next_script_generation: 1,
            gmcp,
            started,
            deadline_ms,
        })
    }

    pub(crate) fn now_ms(&self) -> u64 {
        self.state.borrow().now_ms
    }

    fn callback_context(&self) -> CallbackContext {
        CallbackContext {
            state: Rc::clone(&self.state),
            started: self.started,
            deadline_ms: Arc::clone(&self.deadline_ms),
        }
    }

    /// Load a script file. The same canonical path can only be loaded once.
    pub(crate) fn load(&mut self, path: impl AsRef<Path>) -> anyhow::Result<Option<String>> {
        let path = path.as_ref();
        let canonical = fs::canonicalize(path)
            .with_context(|| format!("resolve script path {}", path.display()))?;
        self.ensure_not_loaded(&canonical)?;
        let source = fs::read_to_string(&canonical)
            .with_context(|| format!("read script {}", canonical.display()))?;
        let script_generation = self.allocate_generation();
        let banner = self.load_source_inner(&canonical, &source, script_generation)?;
        self.load_order.push(canonical.clone());
        self.loaded.insert(
            canonical.clone(),
            ScriptRecord {
                path: canonical,
                script_generation,
                banner: banner.clone(),
            },
        );
        self.flush_gmcp_supports();
        Ok(banner)
    }

    /// Load a script unless its canonical path is already loaded.
    pub(crate) fn load_if_needed(&mut self, path: impl AsRef<Path>) -> anyhow::Result<bool> {
        let path = path.as_ref();
        let canonical = fs::canonicalize(path)
            .with_context(|| format!("resolve script path {}", path.display()))?;
        if self.loaded.contains_key(&canonical) {
            return Ok(false);
        }
        self.load(&canonical)?;
        Ok(true)
    }

    /// Banner declared by a loaded script, if any.
    pub(crate) fn banner_for(&self, path: impl AsRef<Path>) -> Option<String> {
        let canonical = fs::canonicalize(path).ok()?;
        self.loaded.get(&canonical)?.banner.clone()
    }

    /// Reload a loaded script, keeping the old generation on failure.
    pub(crate) fn reload(&mut self, path: impl AsRef<Path>) -> anyhow::Result<Option<String>> {
        let path = path.as_ref();
        let canonical = fs::canonicalize(path)
            .with_context(|| format!("resolve script path {}", path.display()))?;
        let old = self
            .loaded
            .get(&canonical)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("script not loaded: {}", canonical.display()))?;
        let source = fs::read_to_string(&canonical)
            .with_context(|| format!("read script {}", canonical.display()))?;
        let script_generation = self.allocate_generation();
        let banner = self.load_source_inner(&canonical, &source, script_generation)?;
        self.remove_script(old.script_generation);
        self.loaded.insert(
            canonical.clone(),
            ScriptRecord {
                path: canonical,
                script_generation,
                banner: banner.clone(),
            },
        );
        self.flush_gmcp_supports();
        Ok(banner)
    }

    /// Loaded canonical paths in original load order.
    pub(crate) fn loaded_paths_in_order(&self) -> Vec<PathBuf> {
        self.load_order.clone()
    }

    /// Loaded scripts, sorted by canonical path.
    pub(crate) fn scripts(&self) -> Vec<ScriptSummary> {
        let state = self.state.borrow();
        let mut summaries = self
            .loaded
            .values()
            .map(|record| ScriptSummary {
                path: record.path.clone(),
                triggers: state
                    .triggers
                    .iter()
                    .filter(|rule| rule.callback.script_generation == record.script_generation)
                    .count(),
                aliases: state
                    .aliases
                    .iter()
                    .filter(|rule| rule.callback.script_generation == record.script_generation)
                    .count(),
                timers: state
                    .timers
                    .iter()
                    .filter(|timer| timer.callback.script_generation == record.script_generation)
                    .count(),
                gmcp: state
                    .gmcp_callbacks
                    .iter()
                    .filter(|callback| {
                        callback.callback.script_generation == record.script_generation
                    })
                    .count(),
                gmcp_ready: state
                    .gmcp_ready_callbacks
                    .iter()
                    .filter(|callback| callback.script_generation == record.script_generation)
                    .count(),
            })
            .collect::<Vec<_>>();
        summaries.sort_by(|left, right| left.path.cmp(&right.path));
        summaries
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
        let script_generation = self.allocate_generation();
        let banner = self.load_source_inner(&path, source, script_generation)?;
        self.load_order.push(path.clone());
        self.loaded.insert(
            path.clone(),
            ScriptRecord {
                path,
                script_generation,
                banner,
            },
        );
        self.flush_gmcp_supports();
        Ok(())
    }

    fn allocate_generation(&mut self) -> u64 {
        let generation = self.next_script_generation;
        self.next_script_generation += 1;
        generation
    }

    fn remove_script(&self, script_generation: u64) {
        let mut state = self.state.borrow_mut();
        state
            .triggers
            .retain(|rule| rule.callback.script_generation != script_generation);
        state
            .aliases
            .retain(|rule| rule.callback.script_generation != script_generation);
        state
            .timers
            .retain(|timer| timer.callback.script_generation != script_generation);
        state
            .gmcp_callbacks
            .retain(|callback| callback.callback.script_generation != script_generation);
        state
            .gmcp_ready_callbacks
            .retain(|callback| callback.script_generation != script_generation);
        state
            .connection_connect_callbacks
            .retain(|callback| callback.script_generation != script_generation);
        state
            .connection_disconnect_callbacks
            .retain(|callback| callback.script_generation != script_generation);
        state.gmcp_desired.remove(&script_generation);
        state.gmcp_supports_dirty = true;
    }

    /// Script-defined global names, excluding standard and host API globals.
    pub(crate) fn script_global_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for entry in self.lua.globals().pairs::<Value, Value>() {
            let Ok((key, value)) = entry else {
                continue;
            };
            if matches!(value, Value::Nil) {
                continue;
            }
            let Value::String(key) = key else {
                continue;
            };
            let key = key.to_string_lossy().to_string();
            if !self.baseline_globals.contains(&key) {
                names.push(key);
            }
        }
        names.sort();
        names.dedup();
        names
    }

    /// Clear a script global by setting it to nil. Returns false when absent.
    pub(crate) fn clear_global(&self, name: &str) -> Result<bool, String> {
        if self.baseline_globals.contains(name) {
            return Err(format!("cannot clear standard or host API global: {name}"));
        }
        let globals = self.lua.globals();
        let value = globals
            .raw_get::<Value>(name)
            .map_err(|error| error.to_string())?;
        if matches!(value, Value::Nil) {
            return Ok(false);
        }
        globals
            .raw_set(name, Value::Nil)
            .map_err(|error| error.to_string())?;
        Ok(true)
    }

    /// JSON encoding of a global's current value; `None` when absent or nil.
    pub(crate) fn global_json(&self, name: &str) -> Result<Option<GlobalJson>, String> {
        let value = self
            .lua
            .globals()
            .raw_get::<Value>(name)
            .map_err(|error| error.to_string())?;
        if matches!(value, Value::Nil) {
            return Ok(None);
        }
        let mut visiting = HashSet::new();
        let mut budget = JsonBudget::new();
        let value = lua_value_to_json(&value, &mut visiting, &mut budget, 0);
        Ok(Some(GlobalJson {
            value,
            truncated: budget.truncated,
            key_collision: budget.key_collision,
        }))
    }

    /// Read named Lua globals for shell bindings.
    pub(crate) fn shell_vars(&self, names: &[String]) -> BTreeMap<String, String> {
        let globals = self.lua.globals();
        names
            .iter()
            .filter_map(|name| {
                let value = globals.raw_get::<Value>(name.as_str()).ok()?;
                let value = match value {
                    Value::String(value) => value.to_string_lossy().to_string(),
                    Value::Integer(value) => value.to_string(),
                    Value::Number(value) => value.to_string(),
                    Value::Boolean(value) => value.to_string(),
                    _ => return None,
                };
                Some((name.clone(), value))
            })
            .collect()
    }

    /// Drain actions emitted while loading a script.
    pub(crate) fn take_actions(&mut self) -> Vec<ScriptAction> {
        std::mem::take(&mut self.state.borrow_mut().actions)
    }

    pub(crate) fn capture_callback_actions(&self) -> CallbackActionCaptureGuard {
        let mut state = self.state.borrow_mut();
        let previous = state.capture_callback_actions;
        state.capture_callback_actions = true;
        drop(state);
        CallbackActionCaptureGuard {
            state: Rc::clone(&self.state),
            previous,
        }
    }

    pub(crate) fn take_callback_actions(&mut self) -> Vec<ScriptAction> {
        std::mem::take(&mut self.state.borrow_mut().callback_actions)
    }

    /// Replace the host-owned GMCP baseline modules (full module specs).
    pub(crate) fn set_gmcp_baseline(&mut self, specs: &[String]) {
        let names = specs
            .iter()
            .map(|spec| gmcp_spec_name(spec))
            .collect::<BTreeSet<_>>();
        let mut state = self.state.borrow_mut();
        state.gmcp_baseline = names;
        state.gmcp_baseline_specs = specs.to_vec();
        state.gmcp_supports_dirty = true;
        drop(state);
        self.flush_gmcp_supports();
    }

    /// Effective desired GMCP modules from the baseline and all script owners.
    #[cfg(test)]
    pub(crate) fn effective_gmcp_modules(&self) -> Vec<String> {
        let state = self.state.borrow();
        desired_gmcp_set(&state).into_iter().collect()
    }

    /// Effective desired GMCP module specs, preserving baseline versions.
    pub(crate) fn effective_gmcp_specs(&self) -> Vec<String> {
        effective_gmcp_specs_from_state(&self.state.borrow())
    }

    pub(crate) fn gmcp_snapshot(&self) -> GmcpSnapshot {
        let state = self.state.borrow();
        GmcpSnapshot {
            ready: state.gmcp_ready,
            raw: state.gmcp_raw.clone(),
        }
    }

    pub(crate) fn seed_gmcp_cache(&mut self, raw: &HashMap<String, String>) {
        for (module, payload) in raw {
            if is_reserved_gmcp_module(module) {
                continue;
            }
            let json = serde_json::from_str::<JsonValue>(payload).ok();
            let value = self.decode_gmcp(module, payload, json.as_ref());
            if let Some(value) = value
                && let Err(error) = self.set_gmcp_value(module, value)
            {
                tracing::error!(module = %module, %error, "restore gmcp object");
            }
            self.state
                .borrow_mut()
                .gmcp_raw
                .insert(module.clone(), payload.clone());
        }
    }

    fn flush_gmcp_supports(&self) {
        let mut state = self.state.borrow_mut();
        if !state.gmcp_ready || !state.gmcp_supports_dirty {
            return;
        }
        let specs = effective_gmcp_specs_from_state(&state);
        if state.gmcp_advertised_specs.as_deref() != Some(specs.as_slice()) {
            state.push_action(ScriptAction::SendGmcp(gmcp_protocol::core::supports_set(
                &specs,
            )));
            state.gmcp_advertised_specs = Some(specs);
        }
        state.gmcp_supports_dirty = false;
    }

    fn transition_gmcp_ready(&mut self, advertised_specs: Option<Vec<String>>) {
        if self.state.borrow().gmcp_ready {
            return;
        }
        self.clear_gmcp();
        {
            let mut state = self.state.borrow_mut();
            let effective_specs = effective_gmcp_specs_from_state(&state);
            state.gmcp_ready = true;
            state.gmcp_supports_dirty = true;
            state.gmcp_advertised_specs = Some(advertised_specs.unwrap_or(effective_specs));
        }
        self.run_gmcp_ready_callbacks();
        self.flush_gmcp_supports();
    }

    fn transition_gmcp_unready(&mut self) {
        if !self.state.borrow().gmcp_ready {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            state.gmcp_ready = false;
            state.gmcp_supports_dirty = false;
            state.gmcp_advertised_specs = None;
        }
        self.clear_gmcp();
    }

    /// Mark a freshly replaced host ready on an already-live connection and
    /// advertise its full effective module list with one Supports.Set.
    pub(crate) fn activate_connected_gmcp(&mut self) -> Vec<ScriptAction> {
        self.state.borrow_mut().clear_actions();
        if !self.state.borrow().gmcp_ready {
            {
                let mut state = self.state.borrow_mut();
                state.gmcp_ready = true;
                state.gmcp_supports_dirty = true;
                state.gmcp_advertised_specs = None;
            }
            self.run_gmcp_ready_callbacks();
            self.flush_gmcp_supports();
        }
        std::mem::take(&mut self.state.borrow_mut().actions)
    }

    pub(crate) fn on_gmcp_ready(&mut self, advertised_specs: Vec<String>) -> Vec<ScriptAction> {
        self.state.borrow_mut().clear_actions();
        self.transition_gmcp_ready(Some(advertised_specs));
        self.flush_gmcp_supports();
        std::mem::take(&mut self.state.borrow_mut().actions)
    }

    /// Run one line through the host and return its actions and mutation.
    pub(crate) fn on_line(
        &mut self,
        text: &str,
        is_prompt: bool,
    ) -> (Vec<ScriptAction>, LineMutation) {
        self.state.borrow_mut().clear_actions();
        let mutation = self.run_triggers(text, is_prompt);
        self.flush_gmcp_supports();
        let actions = std::mem::take(&mut self.state.borrow_mut().actions);
        (actions, mutation)
    }

    /// Run one event through the host and drain its actions.
    pub(crate) fn on_event(&mut self, event: &ScriptEvent) -> Vec<ScriptAction> {
        self.state.borrow_mut().clear_actions();
        match event {
            ScriptEvent::Line(text) => return self.on_line(text, false).0,
            ScriptEvent::Prompt(text) => return self.on_line(text, true).0,
            ScriptEvent::Gmcp {
                module,
                payload,
                json,
            } => self.on_gmcp(module, payload, json.as_ref()),
            ScriptEvent::GmcpReady => self.transition_gmcp_ready(None),
            ScriptEvent::GmcpDisabled => self.transition_gmcp_unready(),
            ScriptEvent::Tick(now) => self.run_timers(*now),
        }
        self.flush_gmcp_supports();
        std::mem::take(&mut self.state.borrow_mut().actions)
    }

    /// Run the first matching alias. `None` means no alias matched.
    pub(crate) fn on_input(&mut self, line: &str) -> Option<Vec<ScriptAction>> {
        self.state.borrow_mut().clear_actions();
        let matched = {
            let state = self.state.borrow();
            state.aliases.iter().find_map(|alias| {
                let captures = alias.matcher.captures_alias(line)?;
                Some((alias.id, alias.callback.clone(), captures))
            })
        };
        let (id, callback, captures) = matched?;
        let mutation = Rc::new(RefCell::new(LineMutation::default()));
        self.call_callback(id, &callback, &captures, line, &mutation, false, None);
        self.flush_gmcp_supports();
        Some(std::mem::take(&mut self.state.borrow_mut().actions))
    }

    fn on_gmcp(&mut self, module: &str, payload: &str, json: Option<&JsonValue>) {
        if !self.state.borrow().gmcp_ready {
            tracing::trace!(module = %module, "ignoring GMCP payload while not ready");
            return;
        }
        if is_reserved_gmcp_module(module) {
            tracing::warn!(module = %module, "ignoring reserved GMCP module name");
            return;
        }
        let value = self.decode_gmcp(module, payload, json);
        self.state
            .borrow_mut()
            .gmcp_raw
            .insert(module.to_owned(), payload.to_owned());

        if let Some(value) = &value {
            if let Err(error) = self.set_gmcp_value(module, value.clone()) {
                tracing::error!(module = %module, %error, "set gmcp object");
            }
        } else if payload.is_empty()
            && let Err(error) = self.set_gmcp_value(module, Value::Nil)
        {
            tracing::error!(module = %module, %error, "clear empty gmcp object");
        }

        self.run_gmcp_callbacks(module, value, payload);
        let _ = self.run_triggers(module, false);
    }

    fn decode_gmcp(&self, module: &str, payload: &str, json: Option<&JsonValue>) -> Option<Value> {
        if payload.is_empty() {
            return None;
        }
        if payload.len() > GMCP_JSON_MAX_BYTES {
            tracing::warn!(
                module = %module,
                bytes = payload.len(),
                limit = GMCP_JSON_MAX_BYTES,
                "gmcp json too large"
            );
            return None;
        }
        let parsed = json?;
        match json_to_lua(&self.lua, parsed, 0) {
            Ok(value) => Some(value),
            Err(error) => {
                tracing::warn!(module = %module, %error, "gmcp json conversion failed");
                None
            }
        }
    }

    fn set_gmcp_value(&self, module: &str, value: Value) -> mlua::Result<()> {
        if is_reserved_gmcp_module(module) {
            return Err(mlua::Error::RuntimeError(format!(
                "GMCP module {module} uses a reserved key"
            )));
        }
        let mut table = self.gmcp.clone();
        let mut parts = module.split('.').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                table.raw_set(part, value)?;
                return Ok(());
            }
            let next = match table.raw_get::<Value>(part)? {
                Value::Table(next) => next,
                _ => {
                    let next = self.lua.create_table()?;
                    table.raw_set(part, &next)?;
                    next
                }
            };
            table = next;
        }
        Ok(())
    }

    fn run_gmcp_callbacks(&self, module: &str, value: Option<Value>, raw: &str) {
        let callbacks = {
            let state = self.state.borrow();
            state
                .gmcp_callbacks
                .iter()
                .filter(|callback| callback.module == module)
                .cloned()
                .collect::<Vec<_>>()
        };
        let context = self.callback_context();
        for callback in callbacks {
            let data = value.clone().unwrap_or(Value::Nil);
            callback
                .callback
                .call_with_timeout(&context, (data, raw.to_owned()), "gmcp callback");
        }
    }

    fn run_gmcp_phase_callbacks(&self, callbacks: Vec<ScriptCallback>, phase: &str) {
        let context = self.callback_context();
        let label = format!("gmcp {phase} callback");
        for callback in callbacks {
            callback.call_with_timeout(&context, (), &label);
        }
    }

    fn run_gmcp_ready_callbacks(&self) {
        let callbacks = self.state.borrow().gmcp_ready_callbacks.clone();
        self.run_gmcp_phase_callbacks(callbacks, "ready");
    }

    fn run_connection_phase_callbacks(&self, callbacks: Vec<ScriptCallback>, phase: &str) {
        let context = self.callback_context();
        let label = format!("connection {phase} callback");
        for callback in callbacks {
            callback.call_with_timeout(&context, (), &label);
        }
    }

    pub(crate) fn connection_connected(&self) -> bool {
        self.state.borrow().connection_connected
    }

    pub(crate) fn set_connection_connected(&mut self, connected: bool) {
        self.state.borrow_mut().connection_connected = connected;
    }

    /// Transition from disconnected to connected once and run connect hooks.
    pub(crate) fn connect_connection(&mut self) -> Vec<ScriptAction> {
        self.state.borrow_mut().clear_actions();
        if self.state.borrow().connection_connected {
            return Vec::new();
        }
        self.state.borrow_mut().connection_connected = true;
        let callbacks = self.state.borrow().connection_connect_callbacks.clone();
        self.run_connection_phase_callbacks(callbacks, "connect");
        std::mem::take(&mut self.state.borrow_mut().actions)
    }

    /// Transition from connected to disconnected once, resetting connection-
    /// scoped GMCP state before running disconnect hooks.
    pub(crate) fn disconnect_connection(&mut self) -> Vec<ScriptAction> {
        self.state.borrow_mut().clear_actions();
        if !self.state.borrow().connection_connected {
            return Vec::new();
        }
        self.transition_gmcp_unready();
        self.state.borrow_mut().connection_connected = false;
        let callbacks = self.state.borrow().connection_disconnect_callbacks.clone();
        self.run_connection_phase_callbacks(callbacks, "disconnect");
        std::mem::take(&mut self.state.borrow_mut().actions)
    }

    pub(crate) fn reset_connection(&mut self) {
        self.transition_gmcp_unready();
        self.state.borrow_mut().connection_connected = false;
    }

    fn clear_gmcp(&self) {
        let keys = self
            .gmcp
            .pairs::<String, Value>()
            .filter_map(|entry| entry.ok())
            .map(|(key, _)| key)
            .filter(|key| !GMCP_RESERVED_KEYS.contains(&key.as_str()))
            .collect::<Vec<_>>();
        for key in keys {
            if let Err(error) = self.gmcp.raw_set(key, Value::Nil) {
                tracing::error!(%error, "clear gmcp object");
            }
        }
        self.state.borrow_mut().gmcp_raw.clear();
    }

    fn ensure_not_loaded(&self, path: &Path) -> anyhow::Result<()> {
        if self.loaded.contains_key(path) {
            bail!("script already loaded: {}", path.display());
        }
        Ok(())
    }

    fn load_source_inner(
        &mut self,
        path: &Path,
        source: &str,
        script_generation: u64,
    ) -> anyhow::Result<Option<String>> {
        let snapshot = {
            let mut state = self.state.borrow_mut();
            state.script_banner = None;
            (
                state.triggers.len(),
                state.aliases.len(),
                state.timers.len(),
                state.actions.len(),
                state.callback_actions.len(),
                state.gmcp_callbacks.len(),
                state.gmcp_ready_callbacks.len(),
                state.connection_connect_callbacks.len(),
                state.connection_disconnect_callbacks.len(),
                state.next_rule_id,
                state.gmcp_supports_dirty,
            )
        };

        let context = self.callback_context();
        let result = {
            let _timeout = context.timeout(LOAD_TIME_LIMIT);
            let _scope = context.enter_script(script_generation, &path.display().to_string());
            self.lua
                .load(source)
                .set_name(path.display().to_string())
                .exec()
        };

        let banner = {
            let mut state = self.state.borrow_mut();
            if result.is_err() {
                let (
                    triggers_len,
                    aliases_len,
                    timers_len,
                    actions_len,
                    callback_actions_len,
                    gmcp_callbacks_len,
                    gmcp_ready_callbacks_len,
                    connection_connect_callbacks_len,
                    connection_disconnect_callbacks_len,
                    next_rule_id,
                    gmcp_supports_dirty,
                ) = snapshot;
                state.triggers.truncate(triggers_len);
                state.aliases.truncate(aliases_len);
                state.timers.truncate(timers_len);
                state.actions.truncate(actions_len);
                state.callback_actions.truncate(callback_actions_len);
                state.gmcp_callbacks.truncate(gmcp_callbacks_len);
                state
                    .gmcp_ready_callbacks
                    .truncate(gmcp_ready_callbacks_len);
                state
                    .connection_connect_callbacks
                    .truncate(connection_connect_callbacks_len);
                state
                    .connection_disconnect_callbacks
                    .truncate(connection_disconnect_callbacks_len);
                state.gmcp_desired.remove(&script_generation);
                state.next_rule_id = next_rule_id;
                state.gmcp_supports_dirty = gmcp_supports_dirty;
                state.script_banner = None;
                None
            } else {
                state.script_banner.take()
            }
        };

        result
            .with_context(|| format!("load script {}", path.display()))
            .map(|()| banner)
    }

    fn run_triggers(&mut self, line: &str, is_prompt: bool) -> LineMutation {
        let mutation = Rc::new(RefCell::new(LineMutation::default()));
        let trigger_matches = {
            let state = self.state.borrow();
            state
                .triggers
                .iter()
                .filter_map(|rule| {
                    let (captures, span) = rule.matcher.captures_and_span(line)?;
                    Some((rule.id, rule.callback.clone(), captures, span))
                })
                .collect::<Vec<_>>()
        };

        for (id, callback, captures, span) in trigger_matches {
            self.call_callback(id, &callback, &captures, line, &mutation, is_prompt, span);
        }
        mutation.borrow().clone()
    }

    #[allow(clippy::too_many_arguments)]
    fn call_callback(
        &self,
        id: u64,
        callback: &ScriptCallback,
        captures: &[String],
        line: &str,
        mutation: &Rc<RefCell<LineMutation>>,
        is_prompt: bool,
        match_span: Option<Range<usize>>,
    ) {
        let table = match self.lua.create_table() {
            Ok(table) => table,
            Err(error) => {
                tracing::error!(
                    rule = id,
                    source = %callback.source,
                    %error,
                    "create capture table"
                );
                return;
            }
        };
        for (index, capture) in captures.iter().enumerate() {
            if let Err(error) = table.set(index + 1, capture.clone()) {
                tracing::error!(rule = id, source = %callback.source, %error, "set capture");
            }
        }
        let out = match self.lua.create_userdata(LineMutationHandle::new(
            Rc::clone(mutation),
            is_prompt,
            match_span,
        )) {
            Ok(out) => out,
            Err(error) => {
                tracing::error!(
                    rule = id,
                    source = %callback.source,
                    %error,
                    "create line mutation"
                );
                return;
            }
        };
        let context = self.callback_context();
        callback.call_with_timeout(&context, (table, line.to_owned(), out), "script callback");
    }

    fn run_timers(&mut self, now: u64) {
        let mut due = Vec::new();
        let mut keep = Vec::new();
        {
            let mut state = self.state.borrow_mut();
            state.now_ms = now;
            for timer in state.timers.drain(..) {
                if now < timer.next_at {
                    keep.push(timer);
                } else {
                    due.push(timer);
                }
            }

            if due.len() > MAX_TIMER_CALLBACKS_PER_TICK {
                let deferred = due.split_off(MAX_TIMER_CALLBACKS_PER_TICK);
                for timer in deferred {
                    let next_at = timer.interval.map_or_else(
                        || now.saturating_add(1),
                        |interval| now.saturating_add(interval),
                    );
                    keep.push(Timer { next_at, ..timer });
                }
            }

            for timer in &due {
                if let Some(interval) = timer.interval {
                    let steps = (now - timer.next_at) / interval + 1;
                    let next_at = timer.next_at.saturating_add(interval.saturating_mul(steps));
                    keep.push(Timer {
                        next_at,
                        ..timer.clone()
                    });
                }
            }
            state.timers = keep;
        }

        let started = Instant::now();
        let context = self.callback_context();
        for timer in due {
            if started.elapsed() >= TIMER_TICK_BUDGET {
                if timer.interval.is_none() {
                    self.state.borrow_mut().timers.push(Timer {
                        next_at: now.saturating_add(1),
                        ..timer
                    });
                }
                continue;
            }
            timer
                .callback
                .call_with_timeout(&context, (), "timer callback");
        }
    }
}

fn is_reserved_gmcp_module(module: &str) -> bool {
    module
        .split('.')
        .next()
        .is_some_and(|key| GMCP_RESERVED_KEYS.contains(&key))
}

fn default_gmcp_baseline_names() -> BTreeSet<String> {
    gmcp_protocol::DEFAULT_MODULES
        .iter()
        .map(|module| module.name.to_owned())
        .collect()
}

pub(crate) fn default_gmcp_baseline_specs() -> Vec<String> {
    gmcp_protocol::DEFAULT_MODULES
        .iter()
        .map(|module| format!("{} {}", module.name, module.version))
        .collect()
}

fn gmcp_spec_name(spec: &str) -> String {
    spec.split_once(' ')
        .map_or(spec, |(name, _)| name)
        .to_owned()
}

fn effective_gmcp_specs_from_state(state: &HostState) -> Vec<String> {
    let mut specs = state.gmcp_baseline_specs.clone();
    let mut known = state.gmcp_baseline.clone();
    for module in desired_gmcp_set(state) {
        if known.insert(module.clone()) {
            specs.push(format!("{module} 1"));
        }
    }
    specs
}

fn desired_gmcp_set(state: &HostState) -> BTreeSet<String> {
    let mut desired = state.gmcp_baseline.clone();
    for modules in state.gmcp_desired.values() {
        desired.extend(modules.iter().cloned());
    }
    desired
}

fn validate_gmcp_module(module: &str) -> mlua::Result<()> {
    if module.trim().is_empty() || module.chars().any(char::is_whitespace) {
        return Err(mlua::Error::RuntimeError(
            "invalid GMCP module name".to_owned(),
        ));
    }
    if is_reserved_gmcp_module(module) {
        return Err(mlua::Error::RuntimeError(format!(
            "GMCP module {module} uses a reserved key"
        )));
    }
    Ok(())
}

fn snapshot_global_names(lua: &Lua) -> BTreeSet<String> {
    lua.globals()
        .pairs::<Value, Value>()
        .filter_map(|entry| entry.ok())
        .filter_map(|(key, _)| match key {
            Value::String(name) => Some(name.to_string_lossy().to_string()),
            _ => None,
        })
        .collect()
}

struct JsonBudget {
    values_remaining: usize,
    string_bytes_remaining: usize,
    truncated: bool,
    key_collision: bool,
}

impl JsonBudget {
    fn new() -> Self {
        Self {
            values_remaining: GLOBALS_JSON_MAX_VALUES,
            string_bytes_remaining: GLOBALS_JSON_MAX_STRING_BYTES,
            truncated: false,
            key_collision: false,
        }
    }

    fn take_value(&mut self) -> bool {
        if self.values_remaining == 0 {
            self.truncated = true;
            false
        } else {
            self.values_remaining -= 1;
            true
        }
    }

    fn take_string(&mut self, text: &str) -> Option<String> {
        if text.len() > self.string_bytes_remaining {
            self.string_bytes_remaining = 0;
            self.truncated = true;
            None
        } else {
            self.string_bytes_remaining -= text.len();
            Some(text.to_owned())
        }
    }
}

fn truncated_marker() -> JsonValue {
    JsonValue::String(GLOBALS_JSON_TRUNCATED.to_owned())
}

fn lua_value_to_json(
    value: &Value,
    visiting: &mut HashSet<usize>,
    budget: &mut JsonBudget,
    depth: usize,
) -> JsonValue {
    if !budget.take_value() {
        return truncated_marker();
    }
    match value {
        Value::Nil => JsonValue::Null,
        Value::Boolean(value) => JsonValue::Bool(*value),
        Value::Integer(value) => JsonValue::Number((*value).into()),
        Value::Number(value) => serde_json::Number::from_f64(*value)
            .map(JsonValue::Number)
            .unwrap_or_else(|| JsonValue::String(format!("<{value}>"))),
        Value::String(value) => {
            let text = value.to_string_lossy().to_string();
            budget
                .take_string(&text)
                .map_or_else(truncated_marker, JsonValue::String)
        }
        Value::Table(table) => lua_table_to_json(table, visiting, budget, depth),
        Value::Vector(_) => JsonValue::String("<vector>".to_owned()),
        other => JsonValue::String(format!("<{}>", other.type_name())),
    }
}

fn lua_table_to_json(
    table: &Table,
    visiting: &mut HashSet<usize>,
    budget: &mut JsonBudget,
    depth: usize,
) -> JsonValue {
    if depth >= GLOBALS_JSON_MAX_DEPTH {
        return JsonValue::String("<max-depth>".to_owned());
    }
    let pointer = table.to_pointer() as usize;
    if !visiting.insert(pointer) {
        return JsonValue::String("<cycle>".to_owned());
    }

    let max_entries = budget.values_remaining.max(1);
    let mut entries = Vec::new();
    let mut omitted_entries = false;
    for entry in table.pairs::<Value, Value>() {
        if entries.len() >= max_entries {
            omitted_entries = true;
            budget.truncated = true;
            break;
        }
        match entry {
            Ok(entry) => entries.push(entry),
            Err(_) => {
                visiting.remove(&pointer);
                return JsonValue::String("<error>".to_owned());
            }
        }
    }

    let json = if entries.is_empty() {
        JsonValue::Object(serde_json::Map::new())
    } else {
        let mut is_array = true;
        let mut max_index = 0usize;
        for (key, _) in &entries {
            if let Some(index) = lua_table_index(key) {
                max_index = max_index.max(index);
            } else {
                is_array = false;
            }
        }
        if is_array && max_index == entries.len() {
            let mut slots = vec![None; max_index];
            for (key, value) in entries {
                if let Some(index) = lua_table_index(&key) {
                    slots[index - 1] = Some(value);
                }
            }
            let mut values = Vec::new();
            let mut omitted = omitted_entries;
            for value in slots.into_iter().flatten() {
                if budget.values_remaining == 0 {
                    omitted = true;
                    budget.truncated = true;
                    break;
                }
                values.push(lua_value_to_json(&value, visiting, budget, depth + 1));
            }
            if omitted {
                values.push(truncated_marker());
            }
            JsonValue::Array(values)
        } else {
            let mut map = serde_json::Map::new();
            let mut omitted = omitted_entries;
            for (key, value) in entries {
                if budget.values_remaining == 0 {
                    omitted = true;
                    budget.truncated = true;
                    break;
                }
                let key = lua_table_key_to_string(&key, budget);
                if map.contains_key(&key) {
                    budget.key_collision = true;
                }
                map.insert(key, lua_value_to_json(&value, visiting, budget, depth + 1));
            }
            if omitted {
                let key = GLOBALS_JSON_TRUNCATED.to_owned();
                if map.contains_key(&key) {
                    budget.key_collision = true;
                }
                map.insert(key, truncated_marker());
            }
            JsonValue::Object(map)
        }
    };
    visiting.remove(&pointer);
    json
}

fn lua_table_index(key: &Value) -> Option<usize> {
    match key {
        Value::Integer(index) => usize::try_from(*index).ok().filter(|index| *index >= 1),
        Value::Number(number)
            if number.is_finite()
                && number.fract() == 0.0
                && *number >= 1.0
                && *number <= usize::MAX as f64 =>
        {
            Some(*number as usize)
        }
        _ => None,
    }
}

fn lua_table_key_to_string(key: &Value, budget: &mut JsonBudget) -> String {
    match key {
        Value::String(key) => {
            let text = key.to_string_lossy().to_string();
            budget
                .take_string(&text)
                .unwrap_or_else(|| GLOBALS_JSON_TRUNCATED.to_owned())
        }
        Value::Integer(key) => key.to_string(),
        Value::Number(key) => key.to_string(),
        Value::Boolean(key) => key.to_string(),
        other => format!("<{}>", other.type_name()),
    }
}

fn json_to_lua(lua: &Lua, value: &JsonValue, depth: usize) -> mlua::Result<Value> {
    if depth > GMCP_JSON_MAX_DEPTH {
        return Err(mlua::Error::RuntimeError(
            "gmcp json exceeds depth limit".to_owned(),
        ));
    }
    match value {
        JsonValue::Null => Ok(Value::Nil),
        JsonValue::Bool(value) => Ok(Value::Boolean(*value)),
        JsonValue::Number(number) => Ok(number.as_f64().map_or(Value::Nil, Value::Number)),
        JsonValue::String(value) => Ok(Value::String(lua.create_string(value)?)),
        JsonValue::Array(values) => {
            let table = lua.create_table()?;
            for (index, value) in values.iter().enumerate() {
                table.raw_set(index + 1, json_to_lua(lua, value, depth + 1)?)?;
            }
            Ok(Value::Table(table))
        }
        JsonValue::Object(values) => {
            let table = lua.create_table()?;
            for (key, value) in values {
                table.raw_set(key.as_str(), json_to_lua(lua, value, depth + 1)?)?;
            }
            Ok(Value::Table(table))
        }
    }
}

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

    Ok(())
}

fn install_connection_api(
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

fn install_api(lua: &Lua, context: CallbackContext, gmcp: &Table) -> anyhow::Result<()> {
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
    use super::*;

    fn line(text: &str) -> ScriptEvent {
        ScriptEvent::Line(text.to_owned())
    }

    fn gmcp(module: &str, payload: &str) -> ScriptEvent {
        let json = (!payload.is_empty())
            .then(|| gmcp_protocol::parse_json(module, payload))
            .flatten();
        ScriptEvent::Gmcp {
            module: module.to_owned(),
            payload: payload.to_owned(),
            json,
        }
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
    fn timer_callbacks_are_capped_per_tick() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "timers.luau",
            r#"for i = 1, 300 do after(0, function() print("tick") end) end"#,
        )
        .unwrap();

        assert_eq!(
            host.on_event(&ScriptEvent::Tick(0)).len(),
            MAX_TIMER_CALLBACKS_PER_TICK
        );
    }

    #[test]
    fn timer_tick_budget_defers_after_a_slow_callback() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "timers.luau",
            r#"
                after(0, function() while true do end end)
                after(0, function() print("after") end)
            "#,
        )
        .unwrap();

        let actions = host.on_event(&ScriptEvent::Tick(0));
        assert_eq!(actions.len(), 1);
        assert!(matches!(
            &actions[0],
            ScriptAction::Error(text)
                if text.starts_with("timer callback failed: timers.luau:")
        ));
    }

    #[test]
    fn timeout_guard_restores_enclosing_deadline() {
        let context = CallbackContext {
            state: Rc::new(RefCell::new(HostState::default())),
            started: Instant::now(),
            deadline_ms: Arc::new(AtomicU64::new(u64::MAX)),
        };

        let outer = context.timeout(Duration::from_secs(10));
        let outer_deadline = context.deadline_ms.load(Ordering::Relaxed);
        {
            let _inner = context.timeout(Duration::from_secs(1));
            assert!(context.deadline_ms.load(Ordering::Relaxed) < outer_deadline);
        }
        assert_eq!(context.deadline_ms.load(Ordering::Relaxed), outer_deadline);
        {
            let _longer_inner = context.timeout(Duration::from_secs(60));
            assert_eq!(context.deadline_ms.load(Ordering::Relaxed), outer_deadline);
        }
        assert_eq!(context.deadline_ms.load(Ordering::Relaxed), outer_deadline);
        drop(outer);
        assert_eq!(context.deadline_ms.load(Ordering::Relaxed), u64::MAX);
    }

    #[test]
    fn callback_action_capture_splits_callback_actions_from_load_actions() {
        let mut host = ScriptHost::new(0).unwrap();
        host.connect_connection();
        let capture = host.capture_callback_actions();
        host.load_source(
            "split.luau",
            r#"
                print("top")
                connection.on_connect(function()
                    print("hook")
                    send("look")
                    notify("body")
                    completions.replace_hints({ { text = "hint" } })
                end)
            "#,
        )
        .unwrap();
        drop(capture);

        assert_eq!(host.take_actions(), [ScriptAction::Print("top".to_owned())]);
        assert_eq!(
            host.take_callback_actions(),
            [
                ScriptAction::Print("hook".to_owned()),
                ScriptAction::SendInput("look".to_owned()),
                ScriptAction::Notify {
                    title: None,
                    body: "body".to_owned(),
                },
                ScriptAction::ReplaceHints(vec![CompletionHint {
                    text: "hint".to_owned(),
                    commands: Vec::new(),
                }]),
            ]
        );
    }

    #[test]
    fn failed_load_discards_captured_callback_actions() {
        let mut host = ScriptHost::new(0).unwrap();
        host.connect_connection();
        let capture = host.capture_callback_actions();
        let result = host.load_source(
            "bad-split.luau",
            r#"
                print("before")
                connection.on_connect(function() send("ghost") end)
                error("boom")
            "#,
        );
        drop(capture);

        assert!(result.is_err());
        assert!(host.take_actions().is_empty());
        assert!(host.take_callback_actions().is_empty());
    }

    #[test]
    fn immediate_connection_callback_restores_enclosing_timeout() {
        let mut host = ScriptHost::new(0).unwrap();
        host.connect_connection();
        host.load_source(
            "late-connect.luau",
            r#"
                trigger_literal("go", function()
                    connection.on_connect(function() end)
                    while true do end
                end)
            "#,
        )
        .unwrap();

        let actions = host.on_event(&line("go"));
        assert_eq!(actions.len(), 1);
        assert!(matches!(
            &actions[0],
            ScriptAction::Error(text)
                if text.starts_with("script callback failed: late-connect.luau:")
                    && text.contains("script time limit exceeded")
        ));
    }

    #[test]
    fn immediate_gmcp_ready_callback_restores_enclosing_timeout() {
        let mut host = ScriptHost::new(0).unwrap();
        host.on_event(&ScriptEvent::GmcpReady);
        host.load_source(
            "late-ready.luau",
            r#"
                trigger_literal("go", function()
                    gmcp.on_ready(function() end)
                    while true do end
                end)
            "#,
        )
        .unwrap();

        let actions = host.on_event(&line("go"));
        assert_eq!(actions.len(), 1);
        assert!(matches!(
            &actions[0],
            ScriptAction::Error(text)
                if text.starts_with("script callback failed: late-ready.luau:")
                    && text.contains("script time limit exceeded")
        ));
    }

    #[test]
    fn deep_recursion_is_bounded() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "recursion.luau",
            r#"
                trigger_literal("go", function()
                    local function recurse() return recurse() end
                    recurse()
                end)
            "#,
        )
        .unwrap();

        let actions = host.on_event(&line("go"));
        assert_eq!(actions.len(), 1);
        assert!(matches!(
            &actions[0],
            ScriptAction::Error(text)
                if text.starts_with("script callback failed: recursion.luau:")
        ));
    }

    #[test]
    fn gmcp_oversize_payload_is_non_fatal() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"gmcp.receive("M", function(data, raw) print(tostring(data) .. ":" .. #raw) end)"#,
        )
        .unwrap();
        host.on_event(&ScriptEvent::GmcpReady);
        let payload = format!("\"{}\"", "x".repeat(GMCP_JSON_MAX_BYTES + 1));

        assert_eq!(
            host.on_event(&gmcp("M", &payload)),
            [ScriptAction::Print(format!("nil:{}", payload.len()))]
        );
    }

    #[test]
    fn sandbox_blocks_dangerous_base_globals() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "sandbox.luau",
            r#"
                if io ~= nil then print("io") end
                if os ~= nil then print("os") end
                if package ~= nil then print("package") end
                if debug ~= nil then print("debug") end
                if require ~= nil then print("require") end
                if load ~= nil then print("load") end
                if dofile ~= nil then print("dofile") end
                if loadfile ~= nil then print("loadfile") end
                if loadstring ~= nil then print("loadstring") end
                if socket ~= nil then print("socket") end
                if process ~= nil then print("process") end
                if string.dump ~= nil then print("string.dump") end
            "#,
        )
        .unwrap();

        assert!(host.on_event(&line("sandbox")).is_empty());
    }

    #[test]
    fn gmcp_register_and_unregister_emit_supports_messages() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.on_ready(function()
                    gmcp.register("Group")
                    gmcp.unregister("Room.Chars")
                end)
            "#,
        )
        .unwrap();

        assert_eq!(
            host.on_event(&ScriptEvent::GmcpReady),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
            )]
        );
    }

    #[test]
    fn reset_connection_preserves_scripts_and_clears_gmcp() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "state.luau",
            r#"
                marker = "kept"
                trigger_literal("go", function() print(marker) end)
                trigger_literal("check", function() print(tostring(gmcp.M)) end)
                gmcp.receive("M", function() print("data") end)
            "#,
        )
        .unwrap();

        host.on_event(&ScriptEvent::GmcpReady);
        host.on_event(&gmcp("M", r#"{"value":1}"#));
        host.reset_connection();

        assert_eq!(
            host.on_event(&line("go")),
            [ScriptAction::Print("kept".to_owned())]
        );
        assert_eq!(
            host.on_event(&line("check")),
            [ScriptAction::Print("nil".to_owned())]
        );
    }

    #[test]
    fn activate_connected_gmcp_emits_one_supports_set_after_ready_callbacks() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.on_ready(function()
                    gmcp.register("Group")
                end)
            "#,
        )
        .unwrap();

        assert_eq!(
            host.activate_connected_gmcp(),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
            )]
        );
    }

    #[test]
    fn activate_connected_gmcp_emits_one_supports_set_after_ready_unregister() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.register("Group")
                gmcp.on_ready(function()
                    gmcp.unregister("Group")
                end)
            "#,
        )
        .unwrap();

        assert_eq!(
            host.activate_connected_gmcp(),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\"]".to_owned()
            )]
        );
    }

    #[test]
    fn gmcp_ready_reconciles_mismatched_handshake_specs() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source("gmcp.luau", r#"gmcp.register("Group")"#)
            .unwrap();

        assert_eq!(
            host.on_gmcp_ready(vec![
                "Core 1".to_owned(),
                "Char 1".to_owned(),
                "Room 1".to_owned()
            ]),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
            )]
        );
    }

    #[test]
    fn gmcp_ready_with_matching_handshake_sends_no_correction() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source("gmcp.luau", r#"gmcp.register("Group")"#)
            .unwrap();

        assert!(
            host.on_gmcp_ready(vec![
                "Core 1".to_owned(),
                "Char 1".to_owned(),
                "Room 1".to_owned(),
                "Group 1".to_owned()
            ])
            .is_empty()
        );
    }

    #[test]
    fn gmcp_register_at_load_is_allowed() {
        let mut host = ScriptHost::new(0).unwrap();
        assert!(
            host.load_source("gmcp.luau", r#"gmcp.register("Room")"#)
                .is_ok()
        );
    }

    #[test]
    fn gmcp_on_ready_runs_immediately_when_ready() {
        let mut host = ScriptHost::new(0).unwrap();
        host.on_event(&ScriptEvent::GmcpReady);
        host.load_source(
            "gmcp.luau",
            r#"gmcp.on_ready(function() gmcp.register("Group") end)"#,
        )
        .unwrap();

        assert_eq!(
            host.take_actions(),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
            )]
        );
    }

    #[test]
    fn gmcp_register_rejects_reserved_api_keys() {
        let mut host = ScriptHost::new(0).unwrap();
        let error = host
            .load_source("register.luau", r#"gmcp.register("receive.Foo")"#)
            .unwrap_err();
        assert!(format!("{error:#}").contains("uses a reserved key"));
        let error = host
            .load_source("unregister.luau", r#"gmcp.unregister("receive")"#)
            .unwrap_err();
        assert!(format!("{error:#}").contains("uses a reserved key"));
    }

    #[test]
    fn reserved_gmcp_modules_do_not_replace_api_functions() {
        let mut host = ScriptHost::new(0).unwrap();
        host.on_event(&ScriptEvent::GmcpReady);
        host.on_event(&gmcp("receive", r#"{"value":1}"#));

        host.load_source(
            "gmcp.luau",
            r#"gmcp.receive("M", function() print("ok") end)"#,
        )
        .unwrap();
        assert!(host.take_actions().is_empty());
    }

    #[test]
    fn gmcp_object_callbacks_and_raw_are_exposed() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.receive("Char.Vitals", function(data, raw)
                    print(gmcp.Char.Vitals.hp .. ":" .. data.mana .. ":" .. raw .. ":" .. gmcp.get_raw("Char.Vitals"))
                end)
            "#,
        )
        .unwrap();
        host.on_event(&ScriptEvent::GmcpReady);

        assert_eq!(
            host.on_event(&gmcp("Char.Vitals", r#"{"hp":10,"mana":20}"#)),
            [ScriptAction::Print(
                "10:20:{\"hp\":10,\"mana\":20}:{\"hp\":10,\"mana\":20}".to_owned()
            )]
        );
    }

    #[test]
    fn gmcp_nested_arrays_and_null_are_exposed() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.receive("Room.Info", function(data)
                    print(data.name .. ":" .. data.exits.north .. ":" .. data.tags[2] .. ":" .. tostring(data.missing))
                end)
            "#,
        )
        .unwrap();
        host.on_event(&ScriptEvent::GmcpReady);

        assert_eq!(
            host.on_event(&gmcp(
                "Room.Info",
                r#"{"name":"room","exits":{"north":7},"tags":["a","b"],"missing":null}"#
            )),
            [ScriptAction::Print("room:7:b:nil".to_owned())]
        );
    }

    #[test]
    fn gmcp_invalid_json_preserves_object_and_delivers_raw() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.receive("M", function(data, raw)
                    print(tostring(data and data.value) .. ":" .. tostring(gmcp.M.value) .. ":" .. raw)
                end)
            "#,
        )
        .unwrap();
        host.on_event(&ScriptEvent::GmcpReady);

        host.on_event(&gmcp("M", r#"{"value":7}"#));
        assert_eq!(
            host.on_event(&gmcp("M", "not json")),
            [ScriptAction::Print("nil:7:not json".to_owned())]
        );
    }

    #[test]
    fn gmcp_empty_payload_clears_the_module() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.receive("M", function(data, raw)
                    print(tostring(data) .. ":" .. tostring(gmcp.M) .. ":" .. raw)
                end)
            "#,
        )
        .unwrap();
        host.on_event(&ScriptEvent::GmcpReady);

        assert_eq!(
            host.on_event(&gmcp("M", "")),
            [ScriptAction::Print("nil:nil:".to_owned())]
        );
    }

    #[test]
    fn connection_hooks_track_connect_and_disconnect_edges_once() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "conn.luau",
            r#"
                connection.on_connect(function()
                    print("connected:" .. tostring(connection.is_connected()) .. ":" .. tostring(gmcp.is_ready()))
                end)
                connection.on_disconnect(function()
                    print("disconnected:" .. tostring(connection.is_connected()) .. ":" .. tostring(gmcp.is_ready()))
                end)
                trigger_literal("state", function()
                    print(tostring(connection.is_connected()))
                end)
            "#,
        )
        .unwrap();

        assert_eq!(
            host.on_event(&line("state")),
            [ScriptAction::Print("false".to_owned())]
        );
        assert_eq!(
            host.connect_connection(),
            [ScriptAction::Print("connected:true:false".to_owned())]
        );
        assert!(host.connect_connection().is_empty());

        host.on_event(&ScriptEvent::GmcpReady);
        assert_eq!(
            host.disconnect_connection(),
            [ScriptAction::Print("disconnected:false:false".to_owned())]
        );
        assert!(host.disconnect_connection().is_empty());
    }

    #[test]
    fn connection_hooks_are_generation_owned_and_roll_back_on_failed_load() {
        let mut host = ScriptHost::new(0).unwrap();
        assert!(
            host.load_source(
                "bad.luau",
                r#"
                    connection.on_connect(function() print("bad-connect") end)
                    connection.on_disconnect(function() print("bad-disconnect") end)
                    error("boom")
                "#,
            )
            .is_err()
        );
        assert!(host.connect_connection().is_empty());
        assert!(host.disconnect_connection().is_empty());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conn.luau");
        std::fs::write(
            &path,
            r#"
                connection.on_connect(function() print("connect") end)
                connection.on_disconnect(function() print("disconnect") end)
            "#,
        )
        .unwrap();
        host.load(&path).unwrap();
        host.connect_connection();
        host.take_actions();
        std::fs::write(&path, "print('no hooks')").unwrap();
        host.reload(&path).unwrap();
        host.take_actions();
        assert!(host.disconnect_connection().is_empty());
        assert!(host.connect_connection().is_empty());
    }

    #[test]
    fn connection_on_connect_runs_immediately_when_connected() {
        let mut host = ScriptHost::new(0).unwrap();
        host.connect_connection();
        host.load_source(
            "late.luau",
            r#"connection.on_connect(function() print("late") end)"#,
        )
        .unwrap();
        assert_eq!(
            host.take_actions(),
            [ScriptAction::Print("late".to_owned())]
        );
    }

    #[test]
    fn connection_hook_errors_do_not_stop_later_callbacks() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "hooks.luau",
            r#"
                connection.on_connect(function() error("boom") end)
                connection.on_connect(function() print("after") end)
            "#,
        )
        .unwrap();
        let actions = host.connect_connection();
        assert_eq!(actions.len(), 2);
        assert!(matches!(
            &actions[0],
            ScriptAction::Error(text) if text.starts_with("connection connect callback failed: hooks.luau:")
        ));
        assert_eq!(actions[1], ScriptAction::Print("after".to_owned()));
    }

    #[test]
    fn gmcp_ready_is_edge_triggered() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"gmcp.on_ready(function() print("ready") end)"#,
        )
        .unwrap();

        assert_eq!(
            host.on_event(&ScriptEvent::GmcpReady),
            [ScriptAction::Print("ready".to_owned())]
        );
        assert!(host.on_event(&ScriptEvent::GmcpReady).is_empty());
    }

    #[test]
    fn gmcp_payload_is_ignored_while_not_ready() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.receive("M", function() print("received") end)
                trigger_literal("raw", function() print(tostring(gmcp.get_raw("M"))) end)
            "#,
        )
        .unwrap();

        assert!(host.on_event(&gmcp("M", r#"{"value":1}"#)).is_empty());
        assert_eq!(
            host.on_event(&line("raw")),
            [ScriptAction::Print("nil".to_owned())]
        );
    }

    #[test]
    fn gmcp_is_ready_tracks_transitions() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "ready.luau",
            r#"
                trigger_literal("check", function()
                    print(tostring(gmcp.is_ready()))
                end)
            "#,
        )
        .unwrap();

        assert_eq!(
            host.on_event(&line("check")),
            [ScriptAction::Print("false".to_owned())]
        );
        host.on_event(&ScriptEvent::GmcpReady);
        assert_eq!(
            host.on_event(&line("check")),
            [ScriptAction::Print("true".to_owned())]
        );
        host.on_event(&ScriptEvent::GmcpDisabled);
        assert_eq!(
            host.on_event(&line("check")),
            [ScriptAction::Print("false".to_owned())]
        );
    }

    #[test]
    fn gmcp_register_before_ready_is_declarative() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source("gmcp.luau", r#"gmcp.register("Group")"#)
            .unwrap();

        assert!(host.effective_gmcp_modules().contains(&"Group".to_owned()));
        assert!(host.on_event(&ScriptEvent::GmcpReady).is_empty());
        assert_eq!(
            host.effective_gmcp_modules(),
            vec![
                "Char".to_owned(),
                "Core".to_owned(),
                "Group".to_owned(),
                "Room".to_owned()
            ]
        );
    }

    #[test]
    fn gmcp_reload_replaces_full_supports_string() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"
                gmcp.register("Group")
                gmcp.register("Alpha")
            "#,
        )
        .unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.load(&path).unwrap();
        host.on_event(&ScriptEvent::GmcpReady);

        std::fs::write(
            &path,
            r#"
                gmcp.register("Group")
                gmcp.register("Beta")
            "#,
        )
        .unwrap();
        host.reload(&path).unwrap();
        assert_eq!(
            host.take_actions(),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Beta 1\",\"Group 1\"]"
                    .to_owned()
            )]
        );

        std::fs::write(
            &path,
            r#"
                gmcp.register("Group")
                gmcp.register("Beta")
                error("boom")
            "#,
        )
        .unwrap();
        assert!(host.reload(&path).is_err());
        assert!(host.take_actions().is_empty());
        assert_eq!(
            host.effective_gmcp_specs(),
            vec![
                "Core 1".to_owned(),
                "Char 1".to_owned(),
                "Room 1".to_owned(),
                "Beta 1".to_owned(),
                "Group 1".to_owned()
            ]
        );
    }

    #[test]
    fn gmcp_reload_preserves_shared_and_baseline_modules() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.luau");
        let second = dir.path().join("second.luau");
        std::fs::write(&first, r#"gmcp.register("Group")"#).unwrap();
        std::fs::write(
            &second,
            r#"
                gmcp.register("Group")
                gmcp.register("Room")
            "#,
        )
        .unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.load(&first).unwrap();
        host.load(&second).unwrap();
        host.on_event(&ScriptEvent::GmcpReady);

        std::fs::write(&first, "").unwrap();
        host.reload(&first).unwrap();
        assert!(host.take_actions().is_empty());

        std::fs::write(&second, "").unwrap();
        host.reload(&second).unwrap();
        assert_eq!(
            host.take_actions(),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\"]".to_owned()
            )]
        );
        assert_eq!(
            host.effective_gmcp_specs(),
            vec![
                "Core 1".to_owned(),
                "Char 1".to_owned(),
                "Room 1".to_owned()
            ]
        );
    }

    #[test]
    fn gmcp_runtime_registration_emits_full_supports_once() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                trigger_literal("flap", function()
                    gmcp.register("Group")
                    gmcp.unregister("Group")
                end)
                trigger_literal("add", function()
                    gmcp.register("Group")
                end)
            "#,
        )
        .unwrap();
        host.on_event(&ScriptEvent::GmcpReady);

        assert!(host.on_event(&line("flap")).is_empty());
        assert_eq!(
            host.on_event(&line("add")),
            [ScriptAction::SendGmcp(
                "Core.Supports.Set [\"Core 1\",\"Char 1\",\"Room 1\",\"Group 1\"]".to_owned()
            )]
        );
    }

    #[test]
    fn gmcp_depth_limit_is_non_fatal() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"gmcp.receive("M", function(data, raw) print(tostring(data) .. ":" .. #raw) end)"#,
        )
        .unwrap();
        host.on_event(&ScriptEvent::GmcpReady);
        let payload = format!("{}1{}", "[".repeat(66), "]".repeat(66));

        assert_eq!(
            host.on_event(&gmcp("M", &payload)),
            [ScriptAction::Print("nil:133".to_owned())]
        );
    }

    #[test]
    fn gmcp_callback_error_does_not_stop_later_callbacks() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "gmcp.luau",
            r#"
                gmcp.receive("M", function() error("boom") end)
                gmcp.receive("M", function() print("after") end)
            "#,
        )
        .unwrap();
        host.on_event(&ScriptEvent::GmcpReady);

        let actions = host.on_event(&gmcp("M", "{}"));
        assert_eq!(actions.len(), 2);
        assert!(matches!(
            &actions[0],
            ScriptAction::Error(text)
                if text.starts_with("gmcp callback failed: gmcp.luau:")
        ));
        assert_eq!(actions[1], ScriptAction::Print("after".to_owned()));
    }

    #[test]
    fn echo_does_not_feed_triggers() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "echo.luau",
            r#"trigger_literal("marker", function() print("marker") end)"#,
        )
        .unwrap();

        assert_eq!(
            host.on_event(&line("marker")),
            [ScriptAction::Print("marker".to_owned())]
        );
    }

    #[test]
    fn trigger_registered_during_line_starts_next_line() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "reentrant.luau",
            r#"
                trigger_literal("go", function()
                    trigger_literal("later", function() print("later") end)
                end)
            "#,
        )
        .unwrap();

        assert!(host.on_event(&line("go")).is_empty());
        assert_eq!(
            host.on_event(&line("later")),
            [ScriptAction::Print("later".to_owned())]
        );
    }

    #[test]
    fn trigger_captures_and_actions() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "test.luau",
            r#"
                trigger("^say (\\w+)$", function(matches, line)
                    print(matches[1])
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
    fn literal_alias_matches_from_the_input_start() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "tea.luau",
            r#"alias_literal("tea", function() print("tea") end)"#,
        )
        .unwrap();

        assert_eq!(host.on_input("sip tea"), None);
        assert_eq!(host.on_input("asdf tea"), None);
        assert_eq!(host.on_input("teapot"), None);
        assert_eq!(
            host.on_input("tea"),
            Some(vec![ScriptAction::Print("tea".to_owned())])
        );
        assert_eq!(
            host.on_input("tea party"),
            Some(vec![ScriptAction::Print("tea".to_owned())])
        );
    }

    #[test]
    fn literal_alias_passes_trailing_tokens_as_captures() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "args.luau",
            r#"alias_literal("go", function(matches) print(matches[1] .. "/" .. matches[2]) end)"#,
        )
        .unwrap();

        assert_eq!(
            host.on_input("go north east"),
            Some(vec![ScriptAction::Print("north/east".to_owned())])
        );
    }

    #[test]
    fn first_matching_alias_consumes_input() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "test.luau",
            r#"
                alias("^go (\\w+)$", function(matches, line)
                    print(matches[1])
                    send(line)
                end)
                alias_literal("go", function() print("second") end)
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
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "test.luau",
            r#"
                after(100, function() print("once") end)
                every(50, function() print("tick") end)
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
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "test.luau",
            r#"
                trigger_literal("hello", function() print("first") end)
                trigger_literal("hello", function() print("second") end)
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
    fn shell_vars_reads_scalar_globals() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "vars.luau",
            r#"
                char_status = "poisoned"
                count = 3
                flag = true
                ignored = {}
            "#,
        )
        .unwrap();

        let vars = host.shell_vars(&[
            "char_status".to_owned(),
            "count".to_owned(),
            "flag".to_owned(),
            "ignored".to_owned(),
            "missing".to_owned(),
        ]);
        assert_eq!(vars.get("char_status"), Some(&"poisoned".to_owned()));
        assert_eq!(vars.get("count"), Some(&"3".to_owned()));
        assert_eq!(vars.get("flag"), Some(&"true".to_owned()));
        assert!(!vars.contains_key("ignored"));
        assert!(!vars.contains_key("missing"));
    }

    #[test]
    fn duplicate_source_is_rejected() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source("test.luau", "print('loaded')").unwrap();
        assert!(host.load_source("test.luau", "print('again')").is_err());
    }

    #[test]
    fn callback_error_does_not_stop_other_triggers() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "test.luau",
            r#"
                trigger_literal("hello", function() error("boom") end)
                trigger_literal("hello", function() print("after") end)
            "#,
        )
        .unwrap();

        let actions = host.on_event(&line("hello"));
        assert_eq!(actions.len(), 2);
        assert!(matches!(
            &actions[0],
            ScriptAction::Error(text)
                if text.starts_with("script callback failed: test.luau:")
        ));
        assert_eq!(actions[1], ScriptAction::Print("after".to_owned()));
    }

    #[test]
    fn load_file_and_reject_duplicate_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            "trigger_literal('hello', function() print('file') end)",
        )
        .unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.load(&path).unwrap();
        assert!(host.load(&path).is_err());
        assert_eq!(
            host.on_event(&line("hello")),
            [ScriptAction::Print("file".to_owned())]
        );
    }

    #[test]
    fn reload_to_empty_removes_all_registrations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"
                trigger_literal("hello", function() print("trigger") end)
                alias_literal("go", function() print("alias") end)
                after(0, function() print("timer") end)
                gmcp.receive("M", function() print("gmcp") end)
                gmcp.on_ready(function() print("ready") end)
            "#,
        )
        .unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.load(&path).unwrap();
        assert_eq!(host.scripts().len(), 1);
        std::fs::write(&path, "").unwrap();
        host.reload(&path).unwrap();

        assert_eq!(host.scripts().len(), 1);
        assert!(host.on_event(&line("hello")).is_empty());
        assert_eq!(host.on_input("go"), None);
        assert!(host.on_event(&ScriptEvent::Tick(0)).is_empty());
        assert!(host.on_event(&gmcp("M", "{}")).is_empty());
        assert!(host.on_event(&ScriptEvent::GmcpReady).is_empty());
        assert!(host.on_event(&ScriptEvent::GmcpDisabled).is_empty());
    }

    #[test]
    fn reload_replaces_registrations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"
                trigger_literal("hello", function() print("old") end)
                after(10, function() print("old timer") end)
            "#,
        )
        .unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.load(&path).unwrap();
        assert_eq!(
            host.on_event(&line("hello")),
            [ScriptAction::Print("old".to_owned())]
        );

        std::fs::write(
            &path,
            r#"
                trigger_literal("hello", function() print("new") end)
                after(10, function() print("new timer") end)
            "#,
        )
        .unwrap();
        host.reload(&path).unwrap();

        assert_eq!(
            host.on_event(&line("hello")),
            [ScriptAction::Print("new".to_owned())]
        );
        assert_eq!(
            host.on_event(&ScriptEvent::Tick(10)),
            [ScriptAction::Print("new timer".to_owned())]
        );
        assert_eq!(host.scripts().len(), 1);
    }

    #[test]
    fn reload_replaces_all_registration_types() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"
                trigger_literal("hello", function() print("old trigger") end)
                alias_literal("go", function() print("old alias") end)
                after(10, function() print("old timer") end)
                gmcp.receive("M", function() print("old gmcp") end)
                gmcp.on_ready(function() print("old ready") end)
            "#,
        )
        .unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.load(&path).unwrap();

        std::fs::write(
            &path,
            r#"
                trigger_literal("hello", function() print("new trigger") end)
                alias_literal("go", function() print("new alias") end)
                after(10, function() print("new timer") end)
                gmcp.receive("M", function() print("new gmcp") end)
                gmcp.on_ready(function() print("new ready") end)
            "#,
        )
        .unwrap();
        host.reload(&path).unwrap();

        let scripts = host.scripts();
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0].triggers, 1);
        assert_eq!(scripts[0].aliases, 1);
        assert_eq!(scripts[0].timers, 1);
        assert_eq!(scripts[0].gmcp, 1);
        assert_eq!(scripts[0].gmcp_ready, 1);

        assert_eq!(
            host.on_event(&line("hello")),
            [ScriptAction::Print("new trigger".to_owned())]
        );
        assert_eq!(
            host.on_input("go"),
            Some(vec![ScriptAction::Print("new alias".to_owned())])
        );
        assert_eq!(
            host.on_event(&ScriptEvent::Tick(10)),
            [ScriptAction::Print("new timer".to_owned())]
        );
        assert_eq!(
            host.on_event(&ScriptEvent::GmcpReady),
            [ScriptAction::Print("new ready".to_owned())]
        );
        assert_eq!(
            host.on_event(&gmcp("M", "{}")),
            [ScriptAction::Print("new gmcp".to_owned())]
        );
    }

    #[test]
    fn failed_reload_keeps_the_old_banner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(&path, r#"script_banner("old")"#).unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        assert_eq!(host.load(&path).unwrap(), Some("old".to_owned()));

        std::fs::write(&path, "script_banner(").unwrap();
        assert!(host.reload(&path).is_err());
        assert_eq!(host.banner_for(&path), Some("old".to_owned()));

        std::fs::write(&path, r#"script_banner("new")"#).unwrap();
        assert_eq!(host.reload(&path).unwrap(), Some("new".to_owned()));
        assert_eq!(host.banner_for(&path), Some("new".to_owned()));
    }

    #[test]
    fn reload_to_empty_removes_runtime_registrations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"
                trigger_literal("go", function()
                    alias_literal("later", function() print("later") end)
                end)
            "#,
        )
        .unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.load(&path).unwrap();
        assert!(host.on_event(&line("go")).is_empty());
        std::fs::write(&path, "").unwrap();
        host.reload(&path).unwrap();
        assert_eq!(host.on_input("later"), None);
    }

    #[test]
    fn failed_reload_keeps_the_old_generation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"trigger_literal("hello", function() print("old") end)"#,
        )
        .unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.load(&path).unwrap();

        std::fs::write(&path, "trigger_literal(").unwrap();
        assert!(host.reload(&path).is_err());
        assert_eq!(
            host.on_event(&line("hello")),
            [ScriptAction::Print("old".to_owned())]
        );

        std::fs::write(
            &path,
            r#"
                trigger_literal("new", function() print("new") end)
                error("boom")
            "#,
        )
        .unwrap();
        assert!(host.reload(&path).is_err());
        assert_eq!(
            host.on_event(&line("hello")),
            [ScriptAction::Print("old".to_owned())]
        );
        assert!(host.on_event(&line("new")).is_empty());
    }

    #[test]
    fn scripts_report_registration_counts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script.luau");
        std::fs::write(
            &path,
            r#"
                trigger_literal("hello", function() end)
                alias_literal("go", function() end)
                after(10, function() end)
                gmcp.receive("M", function() end)
                gmcp.on_ready(function() end)
            "#,
        )
        .unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.load(&path).unwrap();
        let scripts = host.scripts();
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0].triggers, 1);
        assert_eq!(scripts[0].aliases, 1);
        assert_eq!(scripts[0].timers, 1);
        assert_eq!(scripts[0].gmcp, 1);
        assert_eq!(scripts[0].gmcp_ready, 1);
    }

    #[test]
    fn load_timeout_rolls_back_all_registrations() {
        let mut host = ScriptHost::new(0).unwrap();
        let result = host.load_source(
            "bad.luau",
            r#"
                alias_literal("go", function() print("alias") end)
                after(0, function() print("timer") end)
                gmcp.receive("M", function() print("gmcp") end)
                gmcp.on_ready(function() print("ready") end)
                gmcp.register("Group")
                while true do end
            "#,
        );
        assert!(result.is_err());
        assert!(!host.effective_gmcp_modules().contains(&"Group".to_owned()));
        assert_eq!(host.on_input("go"), None);
        assert!(host.on_event(&ScriptEvent::Tick(0)).is_empty());
        assert!(host.on_event(&gmcp("M", "{}")).is_empty());
        assert!(host.on_event(&ScriptEvent::GmcpReady).is_empty());
        assert!(host.on_event(&ScriptEvent::GmcpDisabled).is_empty());
    }

    #[test]
    fn callback_timeout_does_not_stop_other_triggers() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "loop.luau",
            r#"
                trigger_literal("go", function() while true do end end)
                trigger_literal("go", function() print("after") end)
            "#,
        )
        .unwrap();

        let actions = host.on_event(&line("go"));
        assert_eq!(actions.len(), 2);
        assert!(matches!(
            &actions[0],
            ScriptAction::Error(text)
                if text.starts_with("script callback failed: loop.luau:")
        ));
        assert_eq!(actions[1], ScriptAction::Print("after".to_owned()));
    }

    #[test]
    fn timer_timeout_is_bounded() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "timer.luau",
            r#"after(0, function() while true do end end)"#,
        )
        .unwrap();

        let actions = host.on_event(&ScriptEvent::Tick(0));
        assert_eq!(actions.len(), 1);
        assert!(matches!(
            &actions[0],
            ScriptAction::Error(text)
                if text.starts_with("timer callback failed: timer.luau:")
        ));
    }

    #[test]
    fn sandbox_excludes_host_capabilities() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "sandbox.luau",
            r#"
                trigger_literal("sandbox", function()
                    if os ~= nil then print("os") end
                    if io ~= nil then print("io") end
                    if package ~= nil then print("package") end
                    if debug ~= nil then print("debug") end
                    if require ~= nil then print("require") end
                end)
            "#,
        )
        .unwrap();

        assert!(host.on_event(&line("sandbox")).is_empty());
    }

    #[test]
    fn memory_limit_is_enforced() {
        let mut host = ScriptHost::new(0).unwrap();
        let result = host.load_source("memory.luau", r#"string.rep("x", 128 * 1024 * 1024)"#);
        assert!(result.is_err());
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
            host.on_event(&line("go")),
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
            host.on_event(&line("clear")),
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
            host.on_event(&line("go")),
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

        let actions = host.on_event(&line("bad-text"));
        assert!(matches!(
            actions.as_slice(),
            [ScriptAction::Error(text)]
                if text.starts_with("script callback failed: hints-malformed.luau:")
        ));
        let actions = host.on_event(&line("bad-commands"));
        assert!(matches!(
            actions.as_slice(),
            [ScriptAction::Error(text)]
                if text.starts_with("script callback failed: hints-malformed.luau:")
        ));
        assert_eq!(
            host.on_event(&line("ok")),
            vec![ScriptAction::Print("alive".to_owned())]
        );
    }
}
