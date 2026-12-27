# Script Runtime Ownership

**Status:** implemented on `feat/package-management`; `ScriptedEngine` directly
owns package manager/state/job fields, config/package lifecycle, and
package-job generation handling  
**Branch:** `feat/package-management`  
**Last updated:** 2026-12-27  
**Related:** `plan/architecture.md`, `plan/package-management.md`,
`plan/backlog.md` B-058/B-114/B-117,
`plan/anticipated-blast-radius-template.md`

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
  Engine --> Job[PackageJob / handle + generation]
```

`halbarad-script` owns `ScriptedEngine`, `ScriptHost`, shared outcome types
(`outcome.rs`), and the script/package helper modules (`engine/config_load.rs`,
`host/changes.rs`, `packages.rs`, and
`packages/{job,operations,result,state}.rs`). `ScriptedEngine` owns
`Option<PackageManager>` and `PackageLoadStates`; `packages/job.rs` owns the
single background package job, generation, cancellation, and stale-result
rejection. Package operations return structured outcomes and hints;
`halbarad-slash-commands` formats them into `EngineAction` values. There is no
separate package runtime object in the supervisor or script crate.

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
  state, the single in-flight package job, and package-script reconciliation
  directly; package command helpers operate on `ScriptHost` and engine-owned
  state without an intermediate runtime trait or object.
- Package jobs carry a generation owned by `ScriptedEngine`. Reset and config
  reload increment the generation, cancel the active job, and clear package
  load state; stale results are rejected instead of applying to a new VM.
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

    // Package commands and background completion
    pub fn execute_package_operation(&mut self, operation: PackageOperation) -> Vec<PackageOutcome>;
    pub async fn wait_package_job(&mut self) -> PackageJobResult;
    pub fn finish_package_job(&mut self, result: PackageJobResult) -> Vec<PackageOutcome>;

    // Config/package lifecycle
    pub fn load_startup(
        &mut self,
        config_scripts: &[PathBuf],
        script_root: Option<&Path>,
    ) -> ConfigLoadOutcome;
    pub fn reload_config_connected(
        &mut self,
        gmcp_modules: Option<&[String]>,
        config_scripts: &[PathBuf],
        script_root: Option<&Path>,
    ) -> crate::Result<ConfigLoadOutcome>;
    pub fn reload_config_disconnected(
        &mut self,
        gmcp_modules: Option<&[String]>,
        config_scripts: &[PathBuf],
        script_root: Option<&Path>,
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
- **`/config` reload:** `SessionLifecycle` delegates to
  `ScriptedEngine::reload_config_connected` or `reload_config_disconnected`,
  which reset/invalidate package state, load config scripts, load packages,
  and return ordered actions. The supervisor syncs GMCP modules and routes
  actions.
- **`/reset`:** `SessionLifecycle::reset_script_vm` calls `engine.reset_vm()`
  (cancelling package jobs and clearing package load state), emits clear
  character / GMCP activation / reset notice actions, and syncs GMCP modules.
- **`/packages`:** supervisor parsing produces `PackageOperation`;
  `ScriptedEngine` executes sync requests inline or starts the single
  background job. The event loop waits on `engine.wait_package_job()` and
  applies completion through `engine.finish_package_job()`, then formats
  `PackageOutcome` values.
- **`/scripts` and `/globals`:** supervisor handlers call `ScriptedEngine`
  methods directly.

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
- Reset/config reload package-job cancellation and stale-result tests live on
  `ScriptedEngine`.
