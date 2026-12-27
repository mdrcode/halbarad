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
use mlua::{Function, Lua, LuaOptions, StdLib, Table, Value, VmState};
use serde_json::Value as JsonValue;

use crate::line::LineMutation;
use crate::mutation_api::LineMutationHandle;
use crate::rule::MatchRule;
use crate::{ScriptAction, ScriptEvent};

mod api;
mod gmcp;
mod json;

pub(crate) use self::gmcp::default_gmcp_baseline_specs;
use self::json::{JsonBudget, lua_value_to_json};

const MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const CALLBACK_TIME_LIMIT: Duration = Duration::from_millis(100);
const LOAD_TIME_LIMIT: Duration = Duration::from_secs(1);
const MAX_TIMERS: usize = 1024;
const MAX_TIMER_CALLBACKS_PER_TICK: usize = 256;
const TIMER_TICK_BUDGET: Duration = Duration::from_millis(100);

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
pub struct GlobalSnapshot {
    pub value: JsonValue,
    pub truncated: bool,
    pub key_collision: bool,
}

#[derive(Clone, Debug)]
struct ScriptRecord {
    script_generation: u64,
    banner: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostScriptChange {
    pub old: Option<PathBuf>,
    pub new: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub(crate) struct HostAppliedScript {
    pub path: PathBuf,
    pub banner: Option<String>,
    pub actions: Vec<ScriptAction>,
    pub callback_actions: Vec<ScriptAction>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct HostScriptChangeOutcome {
    pub scripts: Vec<HostAppliedScript>,
    pub trailing_actions: Vec<ScriptAction>,
}

struct PreparedScript {
    path: PathBuf,
    script_generation: u64,
    banner: Option<String>,
    actions: Vec<ScriptAction>,
    callback_actions: Vec<ScriptAction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptSummary {
    pub path: PathBuf,
    pub triggers: usize,
    pub aliases: usize,
    pub timers: usize,
    pub gmcp: usize,
    pub gmcp_ready: usize,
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
        let user_context = lua.create_table().context("create context table")?;
        lua.globals()
            .set("context", &user_context)
            .context("install context table")?;
        api::install_context_api(&lua, callback_context.clone(), &user_context)?;
        api::install_api(&lua, callback_context.clone(), &gmcp)?;
        api::install_connection_api(&lua, callback_context, &connection)?;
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
        self.reload_from(&canonical, &canonical)
    }

    /// Replace a loaded script path with a new source path, preserving load position.
    pub(crate) fn replace(
        &mut self,
        old_path: impl AsRef<Path>,
        new_path: impl AsRef<Path>,
    ) -> anyhow::Result<Option<String>> {
        let old = old_path.as_ref();
        let old = if self.loaded.contains_key(old) {
            old.to_path_buf()
        } else {
            fs::canonicalize(old)
                .with_context(|| format!("resolve script path {}", old.display()))?
        };
        let new = fs::canonicalize(new_path.as_ref())
            .with_context(|| format!("resolve script path {}", new_path.as_ref().display()))?;
        self.reload_from(&old, &new)
    }

    fn reload_from(
        &mut self,
        old_canonical: &Path,
        new_canonical: &Path,
    ) -> anyhow::Result<Option<String>> {
        let old = self
            .loaded
            .get(old_canonical)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("script not loaded: {}", old_canonical.display()))?;
        if old_canonical != new_canonical && self.loaded.contains_key(new_canonical) {
            anyhow::bail!("script already loaded: {}", new_canonical.display());
        }
        let source = fs::read_to_string(new_canonical)
            .with_context(|| format!("read script {}", new_canonical.display()))?;
        let script_generation = self.allocate_generation();
        let banner = self.load_source_inner(new_canonical, &source, script_generation)?;
        self.remove_script(old.script_generation);
        if old_canonical != new_canonical {
            self.loaded.remove(old_canonical);
            if let Some(position) = self
                .load_order
                .iter()
                .position(|path| path == old_canonical)
            {
                self.load_order[position] = new_canonical.to_path_buf();
            } else {
                self.load_order.push(new_canonical.to_path_buf());
            }
        }
        self.loaded.insert(
            new_canonical.to_path_buf(),
            ScriptRecord {
                script_generation,
                banner: banner.clone(),
            },
        );
        self.flush_gmcp_supports();
        Ok(banner)
    }

    /// Apply a batch of script additions, replacements, reloads, and removals.
    ///
    /// New sources are loaded into fresh generations before any old generation
    /// is removed. On failure, all freshly loaded generations are discarded and
    /// the old loaded set remains intact. Registrations and load order are
    /// transactional; Lua globals remain shared-VM state and are not rolled
    /// back, matching single-script reload semantics.
    pub(crate) fn apply_script_changes(
        &mut self,
        changes: &[HostScriptChange],
        capture_callback_actions: bool,
    ) -> anyhow::Result<HostScriptChangeOutcome> {
        let mut resolved_changes = Vec::with_capacity(changes.len());
        let mut seen_old = HashSet::new();
        let mut old_paths = HashSet::new();
        for change in changes {
            if change.old.is_none() && change.new.is_none() {
                bail!("script change must include an old or new path");
            }
            if let Some(old) = &change.old {
                if !seen_old.insert(old.clone()) {
                    bail!("script changed more than once: {}", old.display());
                }
                if !self.loaded.contains_key(old) {
                    bail!("script not loaded: {}", old.display());
                }
                old_paths.insert(old.clone());
            }
        }
        let mut seen_new = HashSet::new();
        for change in changes {
            let new = match &change.new {
                Some(new) => {
                    let canonical = fs::canonicalize(new)
                        .with_context(|| format!("resolve script path {}", new.display()))?;
                    if !seen_new.insert(canonical.clone()) {
                        bail!("script listed more than once: {}", canonical.display());
                    }
                    if self.loaded.contains_key(&canonical) && !old_paths.contains(&canonical) {
                        bail!("script already loaded: {}", canonical.display());
                    }
                    Some(canonical)
                }
                None => None,
            };
            resolved_changes.push((change.old.clone(), new));
        }

        let initial_gmcp_dirty = self.state.borrow().gmcp_supports_dirty;
        let mut prepared = Vec::new();
        let prepare_result: anyhow::Result<()> = (|| {
            for (_, new) in &resolved_changes {
                let Some(path) = new else {
                    continue;
                };
                let source = fs::read_to_string(path)
                    .with_context(|| format!("read script {}", path.display()))?;
                let script_generation = self.allocate_generation();
                let capture = capture_callback_actions.then(|| self.capture_callback_actions());
                let loaded = self.load_source_inner(path, &source, script_generation);
                drop(capture);
                let banner = loaded?;
                let actions = self.take_actions();
                let callback_actions = if capture_callback_actions {
                    self.take_callback_actions()
                } else {
                    Vec::new()
                };
                prepared.push(PreparedScript {
                    path: path.clone(),
                    script_generation,
                    banner,
                    actions,
                    callback_actions,
                });
            }
            Ok(())
        })();

        if let Err(error) = prepare_result {
            for script in &prepared {
                self.remove_script(script.script_generation);
            }
            self.state.borrow_mut().gmcp_supports_dirty = initial_gmcp_dirty;
            return Err(error);
        }

        let replacements = resolved_changes
            .iter()
            .filter_map(|(old, new)| old.as_ref().map(|old| (old.clone(), new.clone())))
            .collect::<HashMap<_, _>>();
        let mut mapped_old = HashSet::new();
        let mut new_order = Vec::with_capacity(self.load_order.len() + prepared.len());
        for path in &self.load_order {
            if let Some(new) = replacements.get(path) {
                mapped_old.insert(path.clone());
                if let Some(new) = new {
                    new_order.push(new.clone());
                }
            } else {
                new_order.push(path.clone());
            }
        }
        for (old, new) in &resolved_changes {
            if let (Some(old), Some(new)) = (old, new)
                && !mapped_old.contains(old)
            {
                new_order.push(new.clone());
            }
        }
        for (old, new) in &resolved_changes {
            if old.is_none()
                && let Some(new) = new
            {
                new_order.push(new.clone());
            }
        }

        for (old, _) in &resolved_changes {
            if let Some(old) = old
                && let Some(record) = self.loaded.remove(old)
            {
                self.remove_script(record.script_generation);
            }
        }

        let mut applied = Vec::with_capacity(prepared.len());
        for script in prepared {
            self.loaded.insert(
                script.path.clone(),
                ScriptRecord {
                    script_generation: script.script_generation,
                    banner: script.banner.clone(),
                },
            );
            applied.push(HostAppliedScript {
                path: script.path,
                banner: script.banner,
                actions: script.actions,
                callback_actions: script.callback_actions,
            });
        }
        self.load_order = new_order;
        self.flush_gmcp_supports();
        let trailing_actions = self.take_actions();
        Ok(HostScriptChangeOutcome {
            scripts: applied,
            trailing_actions,
        })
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
            .iter()
            .map(|(path, record)| ScriptSummary {
                path: path.clone(),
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
            path,
            ScriptRecord {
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
    pub(crate) fn global_json(&self, name: &str) -> Result<Option<GlobalSnapshot>, String> {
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
        Ok(Some(GlobalSnapshot {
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
            ScriptEvent::Prompt(text) => return self.on_line(text, true).0,
            ScriptEvent::Gmcp {
                module,
                payload,
                json,
            } => self.on_gmcp(module, payload, json.as_ref()),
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

#[cfg(test)]
mod tests {
    use halbarad_engine::CompletionHint;
    use halbarad_telnet::gmcp as gmcp_protocol;

    use super::*;

    fn on_line(host: &mut ScriptHost, text: &str) -> Vec<ScriptAction> {
        host.on_line(text, false).0
    }

    fn on_gmcp_ready(host: &mut ScriptHost) -> Vec<ScriptAction> {
        let specs = host.effective_gmcp_specs();
        host.on_gmcp_ready(specs)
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

        let actions = on_line(&mut host, "go");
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
        on_gmcp_ready(&mut host);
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

        let actions = on_line(&mut host, "go");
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

        let actions = on_line(&mut host, "go");
        assert_eq!(actions.len(), 1);
        assert!(matches!(
            &actions[0],
            ScriptAction::Error(text)
                if text.starts_with("script callback failed: recursion.luau:")
        ));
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

        assert!(on_line(&mut host, "sandbox").is_empty());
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

        on_gmcp_ready(&mut host);
        host.on_event(&gmcp("M", r#"{"value":1}"#));
        host.reset_connection();

        assert_eq!(
            on_line(&mut host, "go"),
            [ScriptAction::Print("kept".to_owned())]
        );
        assert_eq!(
            on_line(&mut host, "check"),
            [ScriptAction::Print("nil".to_owned())]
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
            on_line(&mut host, "state"),
            [ScriptAction::Print("false".to_owned())]
        );
        assert_eq!(
            host.connect_connection(),
            [ScriptAction::Print("connected:true:false".to_owned())]
        );
        assert!(host.connect_connection().is_empty());

        on_gmcp_ready(&mut host);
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
        on_gmcp_ready(&mut host);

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
        on_gmcp_ready(&mut host);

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
    fn echo_does_not_feed_triggers() {
        let mut host = ScriptHost::new(0).unwrap();
        host.load_source(
            "echo.luau",
            r#"trigger_literal("marker", function() print("marker") end)"#,
        )
        .unwrap();

        assert_eq!(
            on_line(&mut host, "marker"),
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

        assert!(on_line(&mut host, "go").is_empty());
        assert_eq!(
            on_line(&mut host, "later"),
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

        let actions = on_line(&mut host, "say hi");
        assert_eq!(
            actions,
            [
                ScriptAction::Print("hi".to_owned()),
                ScriptAction::SendInput("look".to_owned())
            ]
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
            on_line(&mut host, "hello"),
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

        let actions = on_line(&mut host, "hello");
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
            on_line(&mut host, "hello"),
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
        assert!(on_line(&mut host, "hello").is_empty());
        assert_eq!(host.on_input("go"), None);
        assert!(host.on_event(&ScriptEvent::Tick(0)).is_empty());
        assert!(host.on_event(&gmcp("M", "{}")).is_empty());
        assert!(on_gmcp_ready(&mut host).is_empty());
        assert!(host.on_event(&ScriptEvent::GmcpDisabled).is_empty());
    }

    #[test]
    fn replace_allows_deleted_old_entry_path() {
        let dir = tempfile::tempdir().unwrap();
        let old_path = dir.path().join("main.luau");
        std::fs::write(
            &old_path,
            r#"trigger_literal("hello", function() print("old") end)"#,
        )
        .unwrap();
        let old_path = fs::canonicalize(&old_path).unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.load(&old_path).unwrap();

        let new_path = dir.path().join("entry.luau");
        std::fs::write(
            &new_path,
            r#"trigger_literal("hello", function() print("new") end)"#,
        )
        .unwrap();
        std::fs::remove_file(&old_path).unwrap();

        host.replace(&old_path, &new_path).unwrap();
        assert_eq!(host.scripts().len(), 1);
        assert_eq!(
            on_line(&mut host, "hello"),
            [ScriptAction::Print("new".to_owned())]
        );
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
            on_line(&mut host, "hello"),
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
            on_line(&mut host, "hello"),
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
            on_line(&mut host, "hello"),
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
            on_gmcp_ready(&mut host),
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
        assert!(on_line(&mut host, "go").is_empty());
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
            on_line(&mut host, "hello"),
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
            on_line(&mut host, "hello"),
            [ScriptAction::Print("old".to_owned())]
        );
        assert!(on_line(&mut host, "new").is_empty());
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
        assert!(on_gmcp_ready(&mut host).is_empty());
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

        let actions = on_line(&mut host, "go");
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

        assert!(on_line(&mut host, "sandbox").is_empty());
    }

    #[test]
    fn memory_limit_is_enforced() {
        let mut host = ScriptHost::new(0).unwrap();
        let result = host.load_source("memory.luau", r#"string.rep("x", 128 * 1024 * 1024)"#);
        assert!(result.is_err());
    }

    #[test]
    fn script_change_batch_rolls_back_on_failure_and_preserves_order() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.luau");
        let b = dir.path().join("b.luau");
        let c = dir.path().join("c.luau");
        std::fs::write(
            &a,
            r#"trigger_literal("go", function() print("old-a") end)"#,
        )
        .unwrap();
        std::fs::write(
            &b,
            r#"trigger_literal("go", function() print("old-b") end)"#,
        )
        .unwrap();
        let a = a.canonicalize().unwrap();
        let b = b.canonicalize().unwrap();

        let mut host = ScriptHost::new(0).unwrap();
        host.apply_script_changes(
            &[
                HostScriptChange {
                    old: None,
                    new: Some(a.clone()),
                },
                HostScriptChange {
                    old: None,
                    new: Some(b.clone()),
                },
            ],
            false,
        )
        .unwrap();
        assert_eq!(host.loaded_paths_in_order(), [a.clone(), b.clone()]);
        assert_eq!(
            on_line(&mut host, "go"),
            [
                ScriptAction::Print("old-a".to_owned()),
                ScriptAction::Print("old-b".to_owned()),
            ]
        );

        std::fs::write(
            &a,
            r#"trigger_literal("go", function() print("new-a") end)"#,
        )
        .unwrap();
        std::fs::write(&b, "function (").unwrap();
        let error = host
            .apply_script_changes(
                &[
                    HostScriptChange {
                        old: Some(a.clone()),
                        new: Some(a.clone()),
                    },
                    HostScriptChange {
                        old: Some(b.clone()),
                        new: Some(b.clone()),
                    },
                ],
                false,
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("load script"));
        assert_eq!(host.loaded_paths_in_order(), [a.clone(), b.clone()]);
        assert_eq!(
            on_line(&mut host, "go"),
            [
                ScriptAction::Print("old-a".to_owned()),
                ScriptAction::Print("old-b".to_owned()),
            ]
        );

        std::fs::write(
            &b,
            r#"trigger_literal("go", function() print("new-b") end)"#,
        )
        .unwrap();
        std::fs::write(
            &c,
            r#"trigger_literal("go", function() print("new-c") end)"#,
        )
        .unwrap();
        let c = c.canonicalize().unwrap();
        host.apply_script_changes(
            &[
                HostScriptChange {
                    old: Some(b.clone()),
                    new: Some(b.clone()),
                },
                HostScriptChange {
                    old: Some(a.clone()),
                    new: None,
                },
                HostScriptChange {
                    old: None,
                    new: Some(c.clone()),
                },
            ],
            false,
        )
        .unwrap();
        assert_eq!(host.loaded_paths_in_order(), [b.clone(), c.clone()]);
        assert_eq!(
            on_line(&mut host, "go"),
            [
                ScriptAction::Print("new-b".to_owned()),
                ScriptAction::Print("new-c".to_owned()),
            ]
        );
    }
}
