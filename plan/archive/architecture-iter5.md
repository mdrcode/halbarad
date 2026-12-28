# Architecture Review — Iteration 5

**Status:** archived 2026-12-28; findings are retained as rationale and open
work is tracked in `plan/backlog.md`.

- Finding 1 (`B-120`): Phases 1–4 and runtime connection lifecycle transitions implemented per `plan/supervisor-async-job.md`; startup preparation and config-time connection deferred pending a config/startup scheme review.
- Finding 2: `B-124`
- Finding 3: resolved (see finding)
- Finding 4: `B-125` (package outcome/hint and `package_output` cleanup landed; wording ownership remains)
- Finding 5: `B-126`
- Finding 6: `B-127`
- Finding 7: `B-128`
- Finding 8: `B-129`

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
  manager, load state, and config/script/package lifecycle; the supervisor owns
  background job scheduling and command execution as documented in
  `plan/script-runtime.md`.
- **Slash-command parser is a pure leaf.** `halbarad-slash-commands` owns
  command vocabulary and parsing without workspace dependencies.
- **Command job ownership is centralized.** The supervisor owns one singleton
  worker job slot, busy refusal, and completion wakeup; `ScriptedEngine` no
  longer owns package jobs or generation state. Config loading and package
  preparation return prepared operations applied on-loop.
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
`/config` are refused while busy.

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
prepare/apply methods on-loop. While a transition is pending, only `/connect`
and `/disconnect` are refused with the shared busy message; other commands and
normal input, ticks, history, rendering, and connection events continue.
Startup config/package preparation and startup endpoint connect remain outside
this transition path.

**Impact:** before Phases 1–3, input, connection events, ticks, and UI updates
paused for the duration of command/config I/O despite the single-threaded
runtime. Command-path I/O is now off-loop, and runtime connect/disconnect
transitions no longer await transport futures inline; startup preparation and
startup endpoint connection remain.

**Action (Phases 1–4 implemented):** the supervisor now runs package, script,
globals export, and config reload preparation on its singleton worker, polls
connection lifecycle transitions on the event loop, and applies all results
on-loop. Lua/VM application stays on the loop. Remaining startup
config/package/script preparation and startup endpoint connection are tracked
by `B-120`.

### 2. Command dispatch has two incompatible control models — B-124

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

### 4. Package command and presentation vocabulary is split across three crates — B-125

**Severity:** Medium.

- `halbarad-slash-commands` owns `PackageCommand` and usage text
  (`crates/halbarad-slash-commands/src/lib.rs`).
- `halbarad-script` owns `PackageOperation`, lifecycle notices, and runtime
  error/remediation text including slash-command hints such as `/reset`,
  `/packages load`, and `/packages reload`
  (`crates/halbarad-script/src/packages/operations.rs`,
  `crates/halbarad-script/src/engine.rs`).
- `halbarad-supervisor` maps `PackageCommand` to `PackageOperation` and formats
  `EngineAction` output (`crates/halbarad-supervisor/src/package_commands.rs`).
  `PackageOutcome`, `PackageHint`, and `package_output.rs` are gone.

Two issues remain:

1. The runtime crate emits inline hints whose meaning is tied to application
   command syntax, while the supervisor owns command dispatch and other
   slash-command wording.
2. `lifecycle_notice` lives in `halbarad-script` and is used by config/package
   loading, while `/scripts` constructs equivalent notices in
   `crates/halbarad-supervisor/src/script_commands.rs`; wording can still drift.

`plan/script-runtime.md` now documents the actual parser/formatting split.

**Action:** keep runtime outcomes structured and presentation-neutral; choose
one owner for slash-command syntax and user-facing remediation wording. The
supervisor is the natural owner of CLI/UX wording; runtime should return
semantic remediation kinds rather than drive command text.

### 5. `ScriptedEngine` is a wide multi-role facade — B-126

**Severity:** Medium.

`ScriptedEngine` owns the wrapped engine, `ScriptHost`, `PackageManager`, load
state, config lifecycle, GMCP bridge, script lifecycle, and package command
entrypoints (`crates/halbarad-script/src/engine.rs`). That ownership is
intentional and documented in `plan/script-runtime.md`; Phase 1–3 updates moved
package job ownership to the supervisor, removed the synchronous package
execution path, and kept `/scripts load|reload` inline. The public surface
remains wide:

- package operations expose `package_preparation_input` and
  `apply_package_preparation` alongside inline script commands and startup
  `load_startup`;
- config/package/script lifecycle APIs expose separate preparation and apply
  entrypoints (`engine.rs`, `engine/config_load.rs`, `packages/operations.rs`);
  startup `load_startup` remains a separate path from prepared reloads.

The prior recommendation to move package runtime out of `halbarad-script` is
not the right fix; keeping package storage in `halbarad-package` and runtime
orchestration in `halbarad-script` is coherent. The remaining issue is internal
componentization and a uniform operation contract.

**Action:** keep `ScriptedEngine` as the owner, but narrow its public surface and
prefer one operation lifecycle — immediate result or background result — rather
than separate startup/config/package paths.

### 6. Canonical script identity is scattered across layers — B-127

**Severity:** Medium/Low.

Filesystem normalization is repeated in several places:

- `ScriptedEngine::run_script_command` canonicalizes a path to query package
  ownership and then calls host load/reload methods that canonicalize again
  (`crates/halbarad-script/src/engine.rs:70`).
- `ScriptHost::load`, `load_prepared`, `banner_for`, and `reload` canonicalize
  paths independently (`crates/halbarad-script/src/host.rs:317-373`).
- Package manifests canonicalize and validate script paths
  (`crates/halbarad-package/src/manifest.rs:60`, `:104`).
- Loaded-script ownership no longer keeps a second path map; `packages/state.rs`
  is now identity helpers and `LoadedScript` records, but callers still rely on
  canonical paths for ownership queries.

Callers must know that package ownership queries require an already-canonical
path; passing a relative or non-normalized path silently returns no owner.

**Action:** make script identity resolution one operation owned by
`ScriptedEngine`/`ScriptHost`/package boundary, with callers passing user paths
and receiving resolved identities. Avoid requiring the supervisor command layer
to pre-canonicalize paths.

### 7. Config reload remains a large multi-concern block in `Supervisor` — B-128

**Severity:** Low/Medium.

Config reload is staged across background `ConfigPreparationInput::prepare`
(loader/validation/script and package preparation, `config_commands.rs`) and
on-loop `Supervisor::apply_loaded_config` (`supervisor.rs`), while
`Supervisor::run_loop` handles `LoadConfig`/`ConfigLoaded` outcomes.
`apply_loaded_config` still combines connected vs disconnected VM reload,
config replacement, transcript limits, shell config application, notices/actions,
and shell-var repolling; tests construct `Supervisor` with private fields to
exercise branches.

**Action:** preserve the prepare/apply split and break `apply_loaded_config`
into smaller explicit stages with focused tests.

### 8. Error-boundary and protocol-helper drift — B-129

**Severity:** Low.

- `AGENTS.md` says workspace crates return `Box<dyn Error + Send + Sync>` at
  boundaries and only the CLI (`main.rs`) uses `anyhow::Result`.
  `halbarad-supervisor`'s public `build`/`run` and `ConfigLoader` use
  `anyhow::Result` (`supervisor.rs:80`, `:155`, `config_commands.rs:9`), with
  `boxed_error` converting errors back in `lib.rs:22`. Either supervisor needs
  the same boxed-error boundary, or the repository convention needs an explicit
  composition-root exception in `AGENTS.md`.
- `halbarad-script` directly imports `halbarad_telnet::gmcp` for
  `Core.Supports.Set` formatting and GMCP JSON parsing (`host/gmcp.rs:3`). The
  architecture document says transport-free GMCP payload decoding belongs to
  `halbarad-protocol`. Move shared GMCP helpers behind `halbarad-protocol`, or
  document telnet as the intended wire vocabulary dependency.

## Suggested order

1. Finish the remaining `B-120` startup preparation/connection deferral after
   the config/startup scheme review; align it with `B-124`'s uniform command
   continuation boundary.
2. Narrow `ScriptedEngine`’s operation surface and unify startup/config/package
   operation contracts (`B-126`).
3. Centralize package/script presentation wording and slash-command syntax
   ownership (`B-125`).
4. Move canonical path identity resolution behind one boundary (`B-127`).
5. Split config reload on-loop apply into explicit stages (`B-128`).
6. Clean up supervisor error-boundary convention and the direct GMCP protocol
   dependency (`B-129`).
