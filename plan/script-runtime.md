# Script Runtime Ownership

**Status:** implemented on `feat/package-management`; `ScriptedEngine` directly
owns package manager/state and config/script/package lifecycle, while the
supervisor owns background preparation and apply scheduling for packages,
scripts, globals export, and config reload
**Branch:** `feat/package-management`  
**Last updated:** 2026-12-27  
**Related:** `plan/architecture.md`, `plan/package-management.md`,
`plan/supervisor-async-job.md`, `plan/backlog.md` B-058/B-114/B-117/B-120

## Goal

Make the VM facade (`ScriptedEngine`) the single owner of script management:
script loading, globals, GMCP state, config/package lifecycle transitions, and
package operations. The supervisor composes the VM and connection; it does not
hold a second script/package coordinator above it.

## Implemented ownership

```mermaid
flowchart TB
  Supervisor --> Session[SessionLifecycle]
  Session --> Engine[ScriptedEngine&lt;TelnetEngine&gt;]
  Engine --> Host[ScriptHost / Luau VM]
  Engine --> Manager[Option&lt;PackageManager&gt; / Git / registry / store]
  Engine --> State[PackageLoadStates]
  Supervisor --> JobSlot[Supervisor JobSlot / worker thread]
  JobSlot -. prepare .-> Manager
  JobSlot -. apply on loop .-> Engine
```

`halbarad-script` owns `ScriptedEngine`, `ScriptHost`, shared outcome types
(`outcome.rs`), and the script/package helper modules (`engine/config_load.rs`,
`host/changes.rs`, `script_lifecycle.rs`, `packages.rs`, and
`packages/{operations,result,state}.rs`). `ScriptedEngine` owns
`Option<PackageManager>` and `PackageLoadStates`; it has no background-job,
busy, generation, or cancellation state. Package operations expose ordinary
prepare/apply methods and return structured outcomes and hints;
`halbarad-slash-commands` parses vocabulary, and the supervisor owns background
job scheduling plus package/script/globals/config command policy and formatting.

`halbarad-package` is storage/domain only:

- registry parsing and atomic writes
- manifest validation
- Git backend abstraction and immutable store materialization
- package manager resolution and prepare/commit operations

It no longer depends on `halbarad-engine` or `halbarad-script`, and it does
not own VM-side package state or background jobs.

Dependency direction is now:

```text
halbarad-script -> halbarad-package -> halbarad-environment
```

## Invariants

- All script and VM mutations go through `ScriptedEngine`: config scripts,
  package load/reload/update/remove, ad-hoc `/scripts` load/reload, `/reset`,
  `/config` reload, and GMCP reset/activation.
- `ScriptedEngine` owns package storage configuration, package load/failure
  state, and package-script reconciliation directly; package command helpers
  operate on `ScriptHost` and engine-owned state without an intermediate
  runtime trait or object.
- Package preparation uses an owned `PackagePreparationInput` and returns an
  opaque `PreparedPackageOperation`. `PackagePreparationInput::prepare` owns its
  bounded total timeout (60s); `ScriptedEngine::apply_package_preparation`
  applies the result on the event loop.
- The supervisor owns the singleton background job slot, busy refusal, worker
  thread, and completion wakeup. While a job is active, application slash
  commands other than `/quit` are refused; `/reset` and `/config` cannot change
  the VM mid-job, so no result generation is needed.
- Runtime connect, disconnect, and connection-loss cleanup use a separate
  supervisor `LifecycleSlot` polled by the event loop. `SessionLifecycle`
  exposes prepare/apply connection methods; a pending transition refuses
  application slash commands except `/quit` while normal input, ticks, history,
  rendering, and server events continue.
- Prepared script and config values carry canonical sources and resolved
  package/script data, so on-loop apply performs only Lua VM and UI work. The
  supervisor worker performs all command-path package/config/script filesystem
  and Git I/O.
- `SessionLifecycle` owns endpoint, connection, journal, start clock, and the
  `ScriptedEngine`; connection-facing GMCP sync and config-load action routing
  stay in the supervisor.
- `halbarad-slash-commands` keeps slash-command vocabulary, parsing, and usage
  only. The supervisor owns `/scripts`, `/globals`, and `/packages` handlers and
  package outcome formatting; handlers take `&mut ScriptedEngine<E>` directly.
- Package loaded-script ownership remains in `PackageLoadStates`; identity
  and redirect lookup are exposed through `ScriptedEngine`.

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
    pub fn package_state(&self, alias: &str) -> PackageLoadState<'_>;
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
    ) -> PackageApplyResult;
    pub fn apply_package_rollback(
        &mut self,
        prepared: PreparedPackageRollback,
    ) -> Vec<PackageOutcome>;

    // Script lifecycle prepare/apply boundary
    pub fn script_preparation_input(
        &self,
        operation: ScriptOperation,
    ) -> ScriptPreparationInput;
    pub fn apply_script_preparation(
        &mut self,
        prepared: PreparedScriptOperation,
    ) -> Vec<EngineAction>;

    // Config/package lifecycle
    pub fn config_preparation_input(&self) -> ConfigPreparationInput;
    pub fn load_startup(
        &mut self,
        config_scripts: &[PathBuf],
        script_root: Option<&Path>,
    ) -> ConfigLoadOutcome;
    pub fn reload_config_connected_prepared(
        &mut self,
        gmcp_modules: Option<&[String]>,
        prepared: PreparedConfigLoad,
    ) -> crate::Result<ConfigLoadOutcome>;
    pub fn reload_config_disconnected_prepared(
        &mut self,
        gmcp_modules: Option<&[String]>,
        prepared: PreparedConfigLoad,
    ) -> crate::Result<ConfigLoadOutcome>;
    pub fn reset_vm(&mut self) -> crate::Result<bool>;
}
```

`ConfigLoadOutcome` carries ordered effects with `ConfigLoadOrigin::Script` or
`Callback` action metadata and structured `PackageOutcome` values. The
supervisor routes script/callback actions and formats package outcomes in
`package_output.rs`, preserving action ordering.

## Operation flows

- **Startup:** `SupervisorBuilder` creates `ScriptedEngine`, configures package
  storage through `open_package_runtime`, creates `SessionLifecycle`, then
  calls `engine.load_startup(config scripts)`. Config scripts load before
  packages; the supervisor routes returned actions.
- **`/config` reload:** the supervisor runs the config loader, validation,
  endpoint normalization, config script reads, and package manifest/script
  preparation in the worker via `ConfigPreparationInput::prepare`. On
  completion, `Supervisor::apply_loaded_config` runs on the event loop;
  `SessionLifecycle` delegates to
  `ScriptedEngine::reload_config_connected_prepared` or
  `reload_config_disconnected_prepared`, applies prepared scripts/packages,
  updates shell/transcript config, routes ordered effects, and connects when
  disconnected. `/config` is refused while another job is active. If a config
  completion arrives while a connection lifecycle transition is pending, the
  supervisor defers applying it until the transition completes.
- **`/connect` and `/disconnect`:** the supervisor starts one `LifecycleSlot`
  transition on the event loop. `SessionLifecycle::prepare_connect` returns an
  owned attempt future; `apply_connected` installs the transport and runs
  connect hooks. `prepare_disconnect` returns a close future;
  `apply_disconnected` runs disconnect hooks and resets the endpoint.
  Connection-loss cleanup uses the same disconnect transition. Startup endpoint
  connection and `/config` reload endpoint connection still await
  `SessionLifecycle::connect` for now.
- **`/reset`:** `SessionLifecycle::reset_script_vm` calls `engine.reset_vm()`
  (clearing package load state), emits clear character / GMCP activation /
  reset notice actions, and syncs GMCP modules. The supervisor refuses `/reset`
  while a background job is active.
- **`/packages`:** supervisor parsing produces `PackageOperation`. Every valid
  package operation starts the supervisor's singleton worker job via
  `PackagePreparationInput::prepare` (registry/manifest/store I/O, Git work,
  package script source reads, and storage commits); completion is applied on
  the event loop through `apply_package_preparation` (Lua/script compilation
  and load from prepared sources, load-state reconciliation, and
  `PackageOutcome` formatting). Failed `add`/`update` applies start a follow-up
  background rollback job before the slot clears.
- **`/scripts`:** `list` stays inline against `ScriptHost`. Valid `load` and
  `reload` commands use `ScriptPreparationInput::prepare` on the worker to
  canonicalize the path, check package ownership, and read the script source;
  `apply_script_preparation` compiles/loads on the event loop and formats
  lifecycle notices.
- **`/globals`:** `list` and `clear` stay inline. `show` and `export` capture a
  `GlobalSnapshot` on the event loop, then the worker serializes pretty JSON
  and performs export file creation/write/cleanup; the prepared actions are
  routed on-loop.

## Out of scope

- Per-package VMs, module/import loading, capability approval, or teardown
  hooks.
- Package manifest/registry/store schema changes.
- Changing `/packages` or `/scripts` user-facing command syntax.
- Rewriting `ScriptHost` batch transaction internals (separate maintainability
  cleanup).

## Verification

- `cargo check --workspace --all-targets`
- `cargo test -p halbarad-script -p halbarad-supervisor -p halbarad-slash-commands -p halbarad-package`
- Supervisor job-slot tests cover completion, busy refusal, errors, and worker
  execution; script package tests cover prepare/apply and the preparation
  timeout.
