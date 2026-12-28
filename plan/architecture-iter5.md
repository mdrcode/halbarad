# Architecture Review — Iteration 5

**Status:** active audit; Phases 1–3 of finding 1 (`B-120`) and runtime
connection lifecycle transitions are implemented per
`plan/supervisor-async-job.md`; startup preparation and config-time connection
are deferred pending a config/startup scheme review; other findings and cleanup
need prioritization.
**Baseline:** review `c25b654` on `feat/package-management`
**Related:** `plan/architecture.md`, `plan/archive/architecture-iter4.md`,
`plan/script-runtime.md`, `plan/package-management.md`, `plan/backlog.md`

## Verdict

The branch is materially cleaner than iteration 4. `halbarad-package` is now
storage/domain only, `halbarad-slash-commands` is a dependency-free
vocabulary/parser crate, and `ScriptedEngine` is the documented single owner of
script/package runtime state. The dependency graph is acyclic and mostly aligns
with `plan/architecture.md`.

The main remaining smell is not crate placement: the supervisor loop still
combines command dispatch, synchronous I/O, UI mutation, and lifecycle control.
Several narrower boundary leaks remain inside the script/package/supervisor
split.

This was a static architecture review; no code was changed.

## Resolved since iteration 4

- **No second composition root in `halbarad-package`.** Package storage owns
  registry, manifests, Git, and store materialization only; it no longer depends
  on `halbarad-engine` or `halbarad-script`. Package runtime orchestration lives
  in `halbarad-script`.
- **Package runtime ownership is explicit.** `ScriptedEngine` owns the package
  manager, load state, background job, and generation handling as documented in
  `plan/script-runtime.md`.
- **Slash-command parser is a pure leaf.** `halbarad-slash-commands` owns
  command vocabulary and parsing without workspace dependencies.
- **Cancellation seams hold up.** Package jobs reject stale results by
  generation in `packages/job.rs`; config loading returns ordered actions.
  `host/changes.rs` was later simplified to sequential script-set changes.
- **Loaded-script ownership is unified.** `ScriptHost` script records carry
  package alias/name ownership metadata, and host queries derive loaded-package
  script views and identities. Package failures are reported immediately
  instead of being stored.

## Significant smells

### 1. Supervisor loop still owns synchronous I/O and heavy command work

**Severity:** High — tracked as `B-120`.

The app runs on a single-threaded Tokio runtime (`src/main.rs:23`).
`event_loop::run` calls synchronous `handle_submit` (`event_loop.rs:209`), which
calls synchronous command handlers (`commands.rs:44`):

- `/scripts` canonicalizes paths and reads script files on the loop;
  `/globals show` serializes JSON and `/globals export` opens/writes/removes
  files on the loop (`script_commands.rs:25`, `:139`, `:211`, `:219`, `:236`).
- `/packages` runs `handle_packages` synchronously (`package_commands.rs:8`).
  Only `Add`, `AddLocal`, `Check`, and `Update` use the background
  `PackageJob` (`packages.rs:40`); `List`, `Info`, `Remove`, `Load`, and `Reload`
  execute synchronously through `operations::execute_sync` (`engine.rs:141`,
  `packages/operations.rs:29`) and can read manifests/scripts and write registry
  state on the loop.
- `/config` runs the config loader callback and synchronous
  `reload_config_connected` / `reload_config_disconnected` inside
  `Supervisor::handle_load_config` (`supervisor.rs:196-312`,
  `session.rs:148-180`), including host filesystem reads and Lua/package
  loading.

**Phase 1 update:** `halbarad-script` no longer owns `PackageJob` or job
generations; the supervisor owns the job slot, busy refusal, worker thread, and
completion wakeup. `Add`, `AddLocal`, `Check`, and `Update` now run through
`PackagePreparationInput::prepare` on the supervisor worker; `List`, `Info`,
`Remove`, `Load`, and `Reload` remain synchronous for Phase 2. `/reset` and
`/config` are refused while busy, and compound lines containing a background
command are rejected before execution.

**Phase 2 update:** every valid `/packages` command now runs through the
supervisor job slot; `operations::execute_sync` and `execute_package_inline`
are removed. Registry/manifest/store reads and add/update/remove storage commits
run in prepare; Lua/script loading, load-state reconciliation, and outcomes run
on-loop. Add/update VM failures report the error and leave committed storage in
place; automatic rollback was later removed as unnecessary complexity. The
documentation drift between `B-117` and the two-path implementation is
resolved.

**Phase 3 update:** `/globals show|export` capture snapshots on-loop and
serialize/write files on the worker; `/config` reload prepares the loader,
validation, config scripts, and packages on the worker, then resets the VM and
applies shell/transcript/package effects on-loop. Package command script source
reads also moved into prepare. The prepared `/scripts load|reload` plan was
later removed: those two commands resolve and read their file inline through
`ScriptedEngine`, accepting small script I/O on the event-loop thread. Other
command paths perform I/O off-loop.

**Phase 4 update (runtime lifecycle transitions):** `/connect`, `/disconnect`,
and connection-loss cleanup run as `LifecycleSlot` futures polled by
`event_loop::run`; completion applies through `SessionLifecycle`
prepare/apply methods on-loop. Slash commands other than `/quit` are refused
while a transition is pending, and normal input, ticks, history, rendering,
and connection events continue. Startup config/package preparation and startup
endpoint connect remain outside this transition path.

**Impact:** before Phases 1–3, input, connection events, ticks, and UI updates
paused for the duration of command/config I/O despite the single-threaded
runtime. Command-path I/O is now off-loop, and runtime connect/disconnect
transitions no longer await transport futures inline; startup preparation and
startup endpoint connection remain.

**Action (Phases 1–3 and runtime lifecycle implemented):** the supervisor now
runs package, script, globals export, and config reload preparation on its
singleton worker, polls connection lifecycle transitions on the event loop, and
applies all results on-loop. Lua/VM application stays on the loop. Remaining
startup/config-path lifecycle I/O is tracked by `B-120`.

### 2. Command dispatch has two incompatible control models

**Severity:** High/Medium.

`commands.rs::handle_submit` walks submitted fragments and handles commands in
two different ways:

- `Config`, `Connect`, `Disconnect`, `Quit`, and `Reset` return `ShellOutcome`
  early (`commands.rs:59`, `:62`, `:75`, `:79`, `:93`, `:131`), abandoning
  remaining fragments and exiting `event_loop::run`.
- `Globals`, `Scripts`, `Packages`, and `PromptEcho` execute inline against
  `ui`, `context`, `session`, `outbound`, and `transcript`, then continue to the
  next fragment (`commands.rs:96-128`).

Whether `cmd1; cmd2` executes `cmd2` therefore depends on which dispatch style
`cmd1` happens to use. The command layer also directly mutates presentation and
session state rather than returning effects for the supervisor to apply. This
makes the `B-120` async redesign harder because there is no single command
continuation boundary at which to defer work.

**Impact:** compound-line semantics are implementation-dependent; command
execution couples parsing, UI mutation, session lifecycle, and I/O; future
commands must choose between two mechanisms.

**Action:** make command handlers return typed intents/effects/continuations.
Let the event loop or supervisor decide fragment queueing, lifecycle
transitions, UI application, and failure handling. Define compound-line
semantics once: either terminal commands stop the line consistently or effects
queue uniformly.

### 3. Loaded-script ownership is duplicated between `PackageLoadStates` and `ScriptHost`

**Severity:** Medium.

`PackageLoadStates` stores alias → `LoadedScript { name, path }`
(`packages/state.rs:30`), while `ScriptHost` independently stores loaded
canonical paths, load order, and generation records (`host.rs` `loaded` /
`load_order`). Package operations manually keep them in sync across load,
reload, conflict, and failure paths (`packages/operations.rs`,
`host/changes.rs`).

Conflict checks query both the host and package state; failed apply paths
update package state while sequential host changes leave earlier script changes
applied; config reload resets both. The invariant is procedural rather than
structural.

**Impact:** drift risk on error/config lifecycle paths; much of
`operations.rs` complexity comes from reconciling two views of loaded scripts.

 **Action:** make one owner authoritative for loaded script records. Keep package
 alias/name metadata attached to host script records, or expose a host query that
 derives `LoadedScript` views. Keep `PackageLoadStates` for failure/status
 metadata rather than a second path map.

**Resolution:** `ScriptHost` script records own `ScriptOwner { alias, name }`;
`package_is_loaded`, `package_loaded_scripts`, and `package_for_path` derive
views from host records. Package operations detach alias metadata on failed
package loads while leaving underlying scripts loaded; persistent failure state
and pre-worker package guards were later removed, so failures report immediately
and package status is loaded or not loaded.

### 4. Package command and presentation vocabulary is split across three crates

**Severity:** Medium.

- `halbarad-slash-commands` owns `PackageCommand`, `UpdateTarget`, and usage text
  (`slash-commands/src/lib.rs:139`).
- `halbarad-script` owns `PackageOperation`, lifecycle notices, and package
  message strings including inline slash-command remediation hints such as
  `/reset` and `/packages load` (`packages/operations.rs`). `PackageOutcome`,
  `PackageHint`, and `package_output.rs` were later removed in favor of direct
  `EngineAction` values.
- `halbarad-supervisor` maps `PackageCommand` → `PackageOperation`
  (`package_commands.rs:18`).

Two issues follow:

1. The runtime crate emits inline hints whose meaning is tied to application
   command syntax, while the supervisor owns command dispatch and other
   slash-command wording.
2. `lifecycle_notice` lives in `halbarad-script` and is used by config/package
   loading, while `/scripts` constructs equivalent notices separately in
   `script_commands.rs`; wording can drift.

`plan/script-runtime.md:38` also says `halbarad-slash-commands` formats outcomes
into `EngineAction`, but actual formatting lives in supervisor
`package_output.rs`. That documentation should be corrected.

**Action:** keep runtime outcomes structured and presentation-neutral; choose
one owner for slash-command syntax and user-facing remediation wording. The
supervisor is the natural owner of CLI/UX wording; runtime should return
semantic remediation kinds rather than drive command text.

### 5. `ScriptedEngine` is a wide multi-role facade, and package scheduling leaks into the supervisor

**Severity:** Medium.

`ScriptedEngine` owns the wrapped engine, `ScriptHost`, `PackageManager`, load
states, config lifecycle, GMCP bridge, script lifecycle, and package command
entrypoints (`engine.rs:26-32`). That ownership is intentional and documented;
Phase 1 removed package job ownership from the facade, though the public surface
remains wide:

- `execute_package_operation`, `wait_package_job`, and `finish_package_job` are
  three separate lifecycle steps (`engine.rs:141`, `:165`, `:169`).
- The event loop imports `PackageJobResult` directly and adds a `Wake::Package`
  branch (`event_loop.rs:22-28`, `:93`, `:126-135`).
- The operation implementation has separate `execute_sync`, `prepare`/`apply`,
  and `load_all` flows (`packages/operations.rs:29`, `:98`, `:136`).

**Phase 1 update:** the three package-job lifecycle methods were replaced by
ordinary `package_preparation_input`, `apply_package_preparation`, and inline
methods. The event loop now uses generic `Wake::Job`; `PackageJobResult` is
gone.

**Phase 2 update:** the inline package branch is removed. All package commands
share one prepare/apply lifecycle; failed add/update applies leave committed
storage in place rather than running a follow-up rollback job. Startup
`load_all` remains the separate startup loading path.

**Phase 3 update:** the facade adds prepared config reload APIs, and package
operations carry prepared script sources. `/scripts load|reload` later moved
back to inline engine commands; the supervisor job path handles package, globals,
and config commands. Startup `load_startup` remains the separate lifecycle
loading path.

The prior recommendation to move package runtime out of `halbarad-script` is
not the right fix; keeping package storage in `halbarad-package` and runtime
orchestration in `halbarad-script` is coherent. The remaining issue is internal
componentization and a uniform operation contract.

**Action:** keep `ScriptedEngine` as the owner, but narrow its public surface and
hide job phases behind one command-operation service inside `halbarad-script` or
`SessionLifecycle`. Prefer one operation lifecycle — immediate result or
background result — rather than sync-inline vs background-job branches.

### 6. Canonical script identity is scattered across layers

**Severity:** Medium/Low.

Filesystem normalization is repeated in several places:

- `ScriptedEngine::run_script_command` canonicalizes a path to query package
  ownership and then calls host load/reload methods that canonicalize again
  (`engine.rs`).
- `ScriptHost::load`, `load_if_needed`, `banner_for`, and `reload` canonicalize
  paths independently (`host.rs:348-399`).
- Package manifests canonicalize and validate script paths
  (`package/manifest.rs:84`, `:128`).
- `PackageLoadStates::owner_for_path` compares raw `PathBuf` equality
  (`packages/state.rs:75`).

Callers must know that package ownership queries require an already-canonical
path; passing a relative or non-normalized path silently returns no owner.

**Action:** make script identity resolution one operation owned by
`ScriptedEngine`/`ScriptHost`/package boundary, with callers passing user paths
and receiving resolved identities. Avoid requiring the supervisor command layer
to pre-canonicalize paths.

### 7. Config reload remains a large multi-concern block in `Supervisor`

**Severity:** Low/Medium.

`handle_load_config` (`supervisor.rs:196-312`) simultaneously invokes the config
loader, validates/mutates shell/help/transcript config, preserves package home,
handles connected vs disconnected VM reset and script/package reload, applies
UI config and transcript limits, builds notices/actions, and connects
endpoints/resets history/context.

The composition root is expected to orchestrate these pieces, but this method
is a change-coupling hotspot, and tests construct `Supervisor` with private
fields to exercise branches (`supervisor.rs:989`, `:1112`, `:1187`, `:1306`,
`:1424`).

**Action:** Phase 3 staged config loading across background prepare
(loader/validation/file discovery) and on-loop apply (shell/transcript config,
VM reset/load, effects, connect). Remaining cleanup is splitting the on-loop
apply into smaller explicit stages.

### 8. Error-boundary and protocol-helper drift

**Severity:** Low.

- `AGENTS.md` says workspace crates return `Box<dyn Error + Send + Sync>` at
  boundaries and only the CLI (`main.rs`) uses `anyhow::Result`.
  `halbarad-supervisor`'s public `build`/`run` and `ConfigLoader` use
  `anyhow::Result` (`supervisor.rs:76`, `:156`), with `boxed_error` converting
  back in `lib.rs:21`. Either supervisor needs the same boxed-error boundary,
  or the repository convention needs an explicit composition-root exception in
  `AGENTS.md`.
- `halbarad-script` directly imports `halbarad_telnet::gmcp` for
  `Core.Supports.Set` formatting and GMCP JSON parsing (`host/gmcp.rs:3`, `:81`,
  `:277`). The architecture document says transport-free GMCP payload decoding
  belongs to `halbarad-protocol`. Move shared GMCP helpers behind
  `halbarad-protocol`, or document telnet as the intended wire vocabulary
  dependency.

## Suggested order

1. **Design and implement `B-120`** around a uniform command continuation model;
   this also resolves the sync/background package split and config-reload loop
   stall.
2. Unify `/packages` execution and narrow `ScriptedEngine`’s operation/job API.
3. Collapse loaded-script ownership to one authoritative state.
4. Centralize package/script presentation wording and slash-command syntax
   ownership; fix `plan/script-runtime.md` and `B-117` drift.
5. Move canonical path identity resolution behind one boundary.
6. Clean up supervisor error-boundary convention and the direct GMCP protocol
   dependency.
