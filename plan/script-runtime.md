# Script Runtime Ownership

**Status:** implemented; updated for the `UserConfig` / `RuntimeConfig` split.
`ScriptedEngine` owns package manager/state and script/package lifecycle; the
supervisor owns background package/globals preparation and apply scheduling and
threads `&mut RuntimeConfig` through package apply; `/scripts load|reload` run
inline through `ScriptedEngine`.
**Last updated:** 2026-12-29
**Related:** `plan/architecture.md`, `plan/package-management.md`,
`plan/supervisor-async-job.md`, `plan/user-config.md`, `plan/backlog.md`
B-058/B-114/B-117/B-120

## Goal

Make the VM facade (`ScriptedEngine`) the single owner of script management:
script loading, globals, GMCP state, package lifecycle transitions, and package
operations. The supervisor composes the VM, connection, and mutable runtime
configuration; it does not hold a second script/package coordinator above it.

## Implemented ownership

```mermaid
flowchart TB
  Supervisor --> Session[SessionLifecycle]
  Session --> Engine[ScriptedEngine&lt;TelnetEngine&gt;]
  Engine --> Host[ScriptHost / Luau VM]
  Engine --> Manager[Option&lt;PackageManager&gt; / Git / registry / store]
  Supervisor --> JobSlot[Supervisor JobSlot / worker thread]
  JobSlot -. prepare .-> Manager
  JobSlot -. apply on loop .-> Engine
```

`halbarad-script` owns `ScriptedEngine`, `ScriptHost`, shared outcome types
(`outcome.rs`), and the script/package helper modules (`host/changes.rs`,
`packages.rs`, and `packages/{operations,state}.rs`).
`ScriptedEngine` owns `Option<PackageManager>`; it has no background-job, busy,
generation, or cancellation state. Package operations
expose ordinary prepare/apply methods and return `EngineAction` values directly;
`halbarad-slash-commands` parses vocabulary, and the supervisor owns background
job scheduling plus package/script/globals command policy and formatting.

`halbarad-package` is storage/domain only:

- registry parsing and atomic writes
- manifest validation
- Git backend abstraction and immutable store materialization
- package manager resolution and mutations

It no longer depends on `halbarad-engine` or `halbarad-script`, and it does
not own VM-side package state or background jobs.

Dependency direction is now:

```text
halbarad-supervisor -> halbarad-config, halbarad-script
halbarad-script -> halbarad-package
halbarad-package -> halbarad-config
halbarad-config -> halbarad-shell
```

## Invariants

- All script and VM mutations go through `ScriptedEngine`: startup config
  scripts, package load/reload/update/remove, ad-hoc `/scripts` load/reload,
  `/reset`, and GMCP reset/activation.
- `ScriptedEngine` owns package storage configuration and package-script
  reconciliation directly; package command helpers operate on `ScriptHost` and
  engine-owned state without an intermediate runtime trait or object.
- Package preparation uses an owned `PackagePreparationInput` and returns an
  opaque `PreparedPackageOperation`. `PackagePreparationInput::prepare` owns its
  bounded total timeout (60s); `ScriptedEngine::apply_package_preparation`
  applies the result on the event loop and mutates `&mut RuntimeConfig` in
  place.
- The supervisor owns the singleton background job slot, busy refusal, worker
  thread, and completion wakeup. While a job is active, application slash
  commands other than `/quit` are refused; `/reset` cannot change the VM
  mid-job, so no result generation is needed.
- Runtime connect, disconnect, and connection-loss cleanup use a separate
  supervisor `LifecycleSlot` polled by the event loop. `SessionLifecycle`
  exposes prepare/apply connection methods; a pending transition refuses
  application slash commands except `/quit` while normal input, ticks, history,
  rendering, and server events continue.
- Prepared package values carry canonical sources and resolved package/script
  data, so on-loop apply performs only Lua VM and UI work. The supervisor worker
  performs command-path package filesystem and Git I/O. `/scripts load|reload`
  are inline and resolve/read their file on the event loop through
  `ScriptedEngine`.
- `SessionLifecycle` owns endpoint, connection, journal, start clock, and the
  `ScriptedEngine`; the supervisor/event loop owns `&mut RuntimeConfig`, applies
  package manifest settings to it in place, and syncs the resulting shell,
  transcript, and UI state; script registrations drive effective GMCP supports.
- `halbarad-slash-commands` keeps slash-command vocabulary, parsing, and usage
  only. The supervisor owns `/scripts`, `/globals`, and `/packages` handlers and
  package outcome formatting; handlers take `&mut ScriptedEngine<E>` directly.
- `ScriptHost` owns loaded script paths and their package alias/name metadata;
  package loaded state, script identity, and redirect lookup derive from host
  records through `ScriptedEngine`. Failures are reported immediately.

## ScriptedEngine API

```rust
impl<E> ScriptedEngine<E> {
    pub fn new(engine: E) -> crate::Result<Self>;

    // Package storage and state
    pub fn open_package_runtime(
        &mut self,
        home: impl Into<PathBuf>,
        git: Arc<dyn GitBackend>,
    ) -> crate::Result<()>;
    pub fn package_is_loaded(&self, alias: &str) -> bool;
    pub fn package_is_configured(&self) -> bool;
    pub fn script_identity(&self, path: &Path) -> String;
    pub fn package_for_script(&self, path: &Path) -> Option<&str>;

    // Package commands and prepare/apply boundary
    pub fn package_preparation_input(
        &self,
        operation: PackageOperation,
    ) -> PackagePreparationInput;
    pub fn apply_package_preparation(
        &mut self,
        prepared: PreparedPackageOperation,
        runtime_config: &mut RuntimeConfig,
    ) -> Vec<EngineAction>;

    // Inline script commands
    pub fn load_script_command(&mut self, path: &str) -> Vec<EngineAction>;
    pub fn reload_script_command(&mut self, path: &str) -> Vec<EngineAction>;

    // Generic script loading
    pub fn load_script(&mut self, path: impl AsRef<Path>) -> crate::Result<ScriptLoadOutcome>;

    // Package lifecycle
    pub fn reset_vm(&mut self) -> crate::Result<bool>;
}
```

Startup script loading and package loading return ordered `EngineAction`s
directly, and the supervisor extends `pending_actions` without a separate
load-time action filter.

## Operation flows

- **Startup:** `SupervisorBuilder` creates `ScriptedEngine`, configures package
  storage through `open_package_runtime`, creates `SessionLifecycle`, then loads
  each configured startup script through the supervisor's startup helper using
  `ScriptedEngine::load_script`. User-config startup scripts load at startup;
  installed packages are not auto-loaded. The supervisor formats startup
  identities and notices and routes returned actions.
- **Package operations:** package `add`/`add-local`/`load`/`reload`/`update`
  prepare off-loop and apply on-loop through `apply_package_preparation`.
  Successful operations call `PackageManifest::apply_to_runtime` on the
  supervisor's `&mut RuntimeConfig`; package runtime shell setting overlays
  apply in load order (last writer wins), using each node's merge/replace
  policy after typed override parsing validates the whole manifest runtime
  block. Package scripts declare GMCP modules via
  `gmcp.register`/`gmcp.unregister`; the event loop then syncs transcript limits
  and UI shell config.
  Reload reapplies settings as newest writer; `/reset` leaves runtime config
  unchanged.
- **`/connect` and `/disconnect`:** the supervisor starts one `LifecycleSlot`
  transition on the event loop. `SessionLifecycle::prepare_connect` returns an
  owned attempt future; `apply_connected` installs the transport and runs
  connect hooks. `prepare_disconnect` returns a close future;
  `apply_disconnected` runs disconnect hooks and resets the endpoint.
  Connection-loss cleanup uses the same disconnect transition. Startup endpoint
  connection still awaits `SessionLifecycle::connect` for now.
- **`/reset`:** `SessionLifecycle::reset_script_vm` calls `engine.reset_vm()`
  (clearing package load state), emits clear character / GMCP activation /
  reset notice actions, and syncs GMCP modules. The supervisor refuses `/reset`
  while a background job is active.
- **`/packages`:** supervisor parsing produces `PackageOperation`. Every valid
  package operation starts the supervisor's singleton worker job via
  `PackagePreparationInput::prepare` (registry/manifest/store I/O, Git work,
  package script source reads, and storage commits); completion is applied on
  the event loop through `apply_package_preparation` (Lua/script compilation,
  load from prepared sources, load-state reconciliation, direct settings
  mutation on `&mut RuntimeConfig`, and `EngineAction` output). Failed
  `add`/`update` applies report the error
  and leave committed storage in place; failed adds remain registered as
  load-failed, and failed updates leave the new commit locked while old loaded
  scripts remain active until reload, reset, or removal.
- **`/scripts`:** `list` stays inline against `ScriptHost`. `load` and `reload`
  run inline through `ScriptedEngine`: they canonicalize the path, check
  package ownership, read the source, compile/load on the event loop, and
  format lifecycle notices.
- **`/globals`:** `list` and `clear` stay inline. `show` and `export` capture a
  `GlobalSnapshot` on the event loop, then the worker serializes pretty JSON
  and performs export file creation/write/cleanup; the prepared actions are
  routed on-loop.

## Out of scope

- Per-package VMs, module/import loading, capability approval, or teardown
  hooks.
- Package manifest/registry/store schema changes.
- Changing `/packages` or `/scripts` user-facing command syntax.

## Verification

- `cargo check --workspace --all-targets`
- `cargo test -p halbarad-script -p halbarad-supervisor -p halbarad-slash-commands -p halbarad-package`
- Supervisor job-slot tests cover completion, busy refusal, errors, and worker
  execution; script package tests cover prepare/apply and the preparation
  timeout.
