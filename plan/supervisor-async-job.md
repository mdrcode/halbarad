# Supervisor Async Jobs

**Status:** Phases 1–3 and runtime connection lifecycle transitions implemented;
startup preparation and config-time connection remain open
**Branch:** `feat/package-management`  
**Last updated:** 2026-12-27  
**Baseline:** `a7d3817` on `feat/package-management`  
**Related:** `plan/architecture-iter5.md`, `plan/script-runtime.md`,
`plan/package-management.md`, `plan/backlog.md` B-120

## Goal

Give the supervisor one centralized mechanism for running an asynchronous
command, while keeping scheduling policy out of every subsystem.

- The supervisor owns the single background-job slot, busy refusal, job
  completion wakeups, and the per-command decision to run inline or in the
  background.
- `halbarad-script`, `halbarad-package`, and other subsystem crates expose
  ordinary synchronous or asynchronous domain methods. They have no job slot,
  busy state, generation, cancellation, label, or worker-runtime knowledge.
- Only one background command may run at a time. Commands submitted while a job
  is active are refused immediately rather than queued.
- A background job never owns or mutates the Lua VM. Its result is applied on
  the event loop through an ordinary subsystem method.
- Background tasks self-enforce a bounded runtime by convention. There is no
  user cancellation command and no supervisor cancellation protocol.
- The event loop remains responsive to input, connection events, ticks,
  rendering, and normal MUD input while a background command runs.

This implements the event-loop boundary required by B-120 and removes the
package-specific job mechanism currently embedded in `ScriptedEngine`.

## Decisions

### Supervisor owns the policy

Each command handler in the supervisor chooses whether that command is inline
or starts the singleton background slot. That choice is not encoded in
`PackageOperation`, `ScriptedEngine`, or any other subsystem API.

Busy refusal is enforced centrally before dispatch:

- While the slot is active, every application slash command is refused with a
  consistent busy message naming the active command.
- `/quit` remains available so the process can exit.
- Normal MUD input, server events, ticks, rendering, and session transport
  events are not gated by the job slot.
- `/config` reload and `/reset` are ordinary commands and are refused while a
  job is active.
- There is no command queue. A refused command is not replayed when the job
  finishes.
- Compound input lines cannot contain a background command. The supervisor
  parses and classifies every fragment before executing any of them; if a line
  has more than one fragment and any fragment is a background command, the
  whole line is rejected with an error notice and no fragment executes.
  Single-fragment background commands run normally, and compound lines without
  background commands retain existing behavior.

### No cancellation or stale-result generations

The singleton slot and busy refusal make supervisor-side cancellation
unnecessary for now:

- There is no `/cancel` command.
- The supervisor does not abort or join a running job when a command is
  refused or when the supervisor is dropped.
- `/quit` exits the process; an in-flight worker thread does not need explicit
  cancellation.
- Because `/reset` and `/config` are refused while busy, the VM cannot be
  reset or reconfigured mid-job. Job generations, stale-result rejection, and
  `invalidate_package_job` disappear from `halbarad-script`.

If a job is dropped with the supervisor, its completion receiver disappears;
any later result from the detached worker is discarded.

### Jobs self-timeout by convention

Every background operation bounds its own total work. A job must eventually
return `Ok` or `Err` without supervisor intervention.

- The convention applies to the whole job, not only individual inner
  operations. For example, `SystemGit`'s per-command timeout does not by itself
  bound a multi-package `check --all` or `update --all`; package preparation
  must impose one overall deadline for the job.
- The supervisor job framework imposes no timeout and does not measure or
  cancel jobs. It trusts the operation implementation to bound itself and
  return `Ok` or `Err`; the deadline lives inside the operation implementation
  alongside its normal error outcome.
- A panic, thread failure, or closed completion channel is reported as a job
  failure and clears the slot.
- Only a genuinely hung operation can keep the slot busy indefinitely; that is
  treated as a bug in the job method, not something the job framework repairs.

### Background execution happens off the event-loop thread

The application runs on a current-thread Tokio runtime (`src/main.rs`), so
`tokio::spawn` alone does not move blocking filesystem work off the event-loop
thread.

The supervisor's job container will run one job on a dedicated OS worker
thread with its own current-thread Tokio runtime (`enable_all`). This:

- isolates synchronous filesystem work and async Git/process work from the
  event loop;
- lets normal async subsystem methods use Tokio timers and processes on the
  worker;
- returns a single owned, `Send` prepared result to the supervisor through a
  oneshot completion channel;
- avoids sharing the event-loop runtime with the worker.

The slot owns the completion receiver and its active command label. The worker
thread is not joined on drop.

### On-loop apply remains a supervisor command step

Some domain work cannot move off the loop: Lua VM mutation, script loading,
session policy, shell/UI updates, and final effects routing.

A background command therefore has two ordinary domain phases:

1. **Prepare** — owned inputs and no VM access; may block or await; may be
   synchronous or asynchronous; runs on the worker thread and returns an owned
   prepared result.
2. **Apply** — synchronous, on-loop domain method that mutates
   `ScriptedEngine`, session, shell, or transcript state and returns effects or
   outcomes.

The supervisor command adapter owns the pairing of these phases. Subsystem
crates do not know that the supervisor runs the prepare phase on a worker or
that only one job is active.

## Architecture

```mermaid
flowchart LR
  Line[submitted input] --> Dispatch[supervisor command dispatch]
  Dispatch -->|slash command| Busy{job slot busy?}
  Busy -->|yes, except /quit| Refuse[busy notice; do not queue]
  Busy -->|no| Policy{inline or background?}
  Policy -->|inline| Inline[normal subsystem method on loop]
  Policy -->|background| Start[JobSlot::start]
  Start --> Worker[worker thread + local Tokio runtime]
  Worker -->|prepared result / error / panic| SlotResult[slot completion]
  SlotResult --> Wake[Wake::Job]
  Wake --> Apply[supervisor apply method on loop]
  Apply --> Effects[EngineAction / Notice / session changes]
```

### Supervisor job container

Add a supervisor-private job module (for example
`crates/halbarad-supervisor/src/job.rs`) containing:

- `JobSlot` — holds `Option<ActiveJob>` and exposes `is_busy`, `try_start`, and
  completion polling;
- `ActiveJob` — command label, completion receiver, and worker ownership;
- a worker-launch helper that executes a `Send + 'static` future on a dedicated
  thread with a local current-thread Tokio runtime and sends its result through
  a oneshot channel;
- supervisor-owned completion payloads or command continuations carrying only
  data needed for on-loop apply.

The slot has no domain imports and no command-specific branching. The
supervisor's event loop owns the slot and matches `Wake::Job`; command-specific
apply logic lives in the corresponding supervisor command module.

### Event loop

- Replace `Wake::Package(PackageJobResult)` with a generic `Wake::Job(...)`
  wakeup.
- `tokio::select!` keeps polling history, input, ticker, connection events, and
  the slot completion.
- On completion, the event loop clears the active slot and applies the
  supervisor-owned completion on the loop, routing resulting actions through
  the existing `apply_runtime_actions` / outbound / transcript path.
- A failed or panicked worker becomes a normal error notice and clears the
  slot; it must not leave commands permanently refused.

### Command dispatch

Command dispatch gains one central busy gate and a small distinction between:

- **inline command**: executes its normal domain method immediately and returns
  actions/outcome as today;
- **background command**: constructs the owned prepare phase, calls
  `JobSlot::try_start`, and returns without touching the VM yet.

The command handler pre-scans all fragments for background commands before
executing any fragment, so a rejected compound line cannot partially run
inline fragments or start a job. Busy refusal happens before either path.
`/quit` is exempted from the refusal gate. Existing immediate commands
(in-memory queries, help/usage, prompt-echo setting) do not start a job.

The command layer must not inspect or mutate package/script job internals.
Supervisor command adapters are the only place that decide which subsystem
method is background work and which result applies to which domain state.

## Subsystem boundary changes

### `halbarad-script`

Remove the package-owned scheduling layer from `ScriptedEngine`:

- Delete `packages/job.rs` (`PackageJob`, `PackageJobResult`, generation and
  handle ownership).
- Delete `ScriptedEngine::package_job`,
  `execute_package_operation`'s busy branch,
  `wait_package_job`, `finish_package_job`, `package_is_busy`,
  `invalidate_package_job`, and `BUSY_ERROR`.
- Remove `PackageOperation::is_background`; whether a command is inline or
  background is supervisor policy.
- Remove `tokio` runtime/task dependencies from `halbarad-script` production
  code where they exist only for `PackageJob`.
- Keep `ScriptedEngine` as the owner of `PackageManager`, `PackageLoadStates`,
  `ScriptHost`, and all VM/script mutations.

Expose ordinary package domain operations instead:

- an owned prepare method/future taking `PackageOperation` plus a cloned
  `PackageManager` (or equivalent owned preparation input) and returning a
  prepared result without touching the VM;
- an on-loop apply method taking that prepared result and updating
  `PackageManager`/`ScriptHost`/`PackageLoadStates` and returning
  `EngineAction`s;
- existing synchronous package methods remain normal methods for inline
  operations until their filesystem work is migrated.

Package prepare methods do not know about the supervisor slot, command labels,
workers, or generations. Each preparation method owns its own deadline; the
supervisor job framework trusts it and applies no timeout.

### `halbarad-package`

Remains storage/domain only. It keeps the Git backend abstraction, store and
registry logic, and its own Git timeouts. It gains no job or supervisor
concepts. Any overall package-job deadline belongs to the package preparation
method.

### Other subsystems

- `halbarad-script`/`halbarad-shell` keep on-loop VM and UI ownership.
- `halbarad-supervisor` owns all preparation/apply pairing and command policy.
- `halbarad-tui` and transport crates are unchanged.

## Command migration

### Phase 1 — central slot and existing package background operations

Move the currently backgrounded package operations (`add`, `add-local`,
`check`, `update`) onto the supervisor job slot first:

1. Add the generic supervisor `JobSlot` and worker helper.
2. Expose ordinary package prepare/apply methods from `halbarad-script`,
   enforce the overall package-preparation deadline inside that preparation
   implementation, and remove the script-owned `PackageJob`.
3. Update supervisor package command handling to choose preparation via the
   job slot for those operations, then apply prepared results on the loop.
4. Add central busy refusal for all slash commands while the slot is active,
   preserving `/quit`.
5. Replace `Wake::Package` with `Wake::Job`; remove package-job imports from
   the event loop.
6. Remove/replace the script-crate tests for package-job cancellation and stale
   generations with supervisor job-slot and busy-policy tests.

Phase 1 preserves the existing package prepare/apply storage sequencing unless
a change is required to keep package I/O off the loop; the job framework and
script crate boundary are the primary deliverable.

### Phase 2 — remaining package I/O

Migrate the rest of `/packages` (`list`, `info`, `remove`, `load`, `reload`),
plus storage commit work currently reached from `operations::apply`:

- package registry/manifest/store filesystem work moves into a background
  prepare phase;
- Lua/script load, load-state reconciliation, and effect/outcome routing stay
  on the loop;
- where on-loop VM loading can fail after a storage mutation (add/update),
  report the error and leave committed storage in place rather than adding
  rollback machinery;
- remove the `execute_sync`/background split once all package operations have
  one path.

`plan/package-management.md` must be updated when this changes package job
ownership.

**Phase 2 implemented:** all valid `/packages` commands now use the supervisor
job slot and one prepare/apply lifecycle; `operations::execute_sync` and
`execute_package_inline` are removed. Package registry/manifest/store reads,
Git work, and add/update/remove storage commits run in the worker prepare
phase. Lua/script loading, load-state reconciliation, and outcome routing run
on-loop. When an add/update apply fails after a storage commit, the supervisor
reports the error and leaves committed storage in place; automatic rollback was
later removed to keep the job slot to one prepare/apply cycle.
`plan/package-management.md` and `plan/script-runtime.md` were updated.

### Phase 3 — scripts, globals, and config I/O

Move command filesystem/network work into background prepare methods while
keeping VM and UI work on the loop:

- `/scripts load|reload`: resolve/canonicalize paths, check package ownership,
  and read script files in the background; compile/load/apply in
  `ScriptHost` on the loop. `/scripts list` remains inline.
- `/globals show|export`: capture the JSON-ready snapshot on the loop, then
  serialize/write/remove files in the background; list/clear remain inline.
- `/config` reload: run the config loader and config validation/file discovery
  in the background; reset/reload VM, load prepared scripts/packages, apply
  shell/transcript config, and route effects on the loop.
- Keep `/config` show and `/reset` inline but subject to the busy gate.

After Phase 3, no command path should perform package/config/script filesystem
or Git network I/O on the event-loop thread.

**Phase 3 implemented:** `/scripts load|reload` prepare canonical paths,
package ownership checks, and script sources on the worker; `apply` compiles
and loads on-loop. `/globals show|export` capture a `GlobalSnapshot` on-loop,
then serialize and write/remove export files on the worker; `list`/`clear`
remain inline. `/config` reload prepares the loader result, validation,
config scripts, and package script sources on the worker;
`Supervisor::apply_loaded_config` resets/reloads the VM, applies shell and
transcript config, and routes effects on-loop without changing connection state.
Package `add`, `update`, `load`, `reload`, and config package loading also read
script sources during prepare and apply them on-loop. `/config` show and
`/reset` remain inline and busy-gated. Startup/lifecycle loading remains tracked
under `B-120`.

**Simplification:** the prepared script plan was later removed. `/scripts
load|reload` now canonicalize, check package ownership, and read the file
inline through `ScriptedEngine::load_script_command`/`reload_script_command`,
accepting small script file I/O on the event loop. The script job completion
and `script_lifecycle.rs` are gone; other command paths remain off-loop.

### Phase 4 — runtime connection lifecycle transitions (implemented)

`/connect`, `/disconnect`, and connection-loss cleanup are separate from the
command job slot and run on the event-loop runtime:

- `LifecycleSlot` owns at most one pending connect or disconnect future.
  `event_loop::run` polls it alongside history, input, ticks, connection
  events, and the command job slot; completion returns
  `ShellOutcome::ConnectFinished` or `ShellOutcome::DisconnectFinished`.
- `SessionLifecycle::prepare_connect` checks the session is disconnected,
  captures effective GMCP modules, resets connection-scoped engine state, and
  returns an owned connection future. `apply_connected` installs the
  connection, runs connect hooks, syncs GMCP modules, and sets the endpoint.
- `SessionLifecycle::prepare_disconnect` takes the transport out of the slot
  and returns a close future. `apply_disconnected` runs disconnect hooks and
  returns to the disconnected endpoint.
- Transport futures stay on the event-loop Tokio runtime because
  `TelnetConnection` owns a Tokio `TcpStream` registered there; they are not
  moved to the worker thread.
- While a lifecycle transition is pending, application slash commands other
  than `/quit` are refused with a lifecycle busy message; normal MUD input,
  ticks, history, rendering, and server events continue. `/quit` drops the
  pending future.
- A config reload job that completes while a lifecycle transition is pending
  is skipped with a warning notice.
- Deferred pending a config/startup scheme review: startup config/package/script
  preparation still runs synchronously on the main thread, and startup endpoint
  connection still awaits `SessionLifecycle::connect` inline rather than using
  `LifecycleSlot`.

## Acceptance criteria

- `ScriptedEngine` has no `PackageJob`, busy flag, generation, wait, finish, or
  invalidation API; `halbarad-script` has no production job scheduler.
- The supervisor has exactly one async command slot and one generic completion
  wakeup; `event_loop.rs` imports no `PackageJobResult`.
- Starting a background command while the slot is active returns one consistent
  busy notice; no other slash command executes or queues; `/quit` still exits.
- A multi-fragment input line containing a background command is rejected
  before any fragment executes; single-fragment background commands still run.
- While a background job is active, connection events, ticks, input handling,
  and rendering continue.
- A completed background job applies on the event loop through the ordinary
  domain apply method; result/effect ordering matches the prior behavior.
- A failed, timed-out, or panicked background job clears the slot and informs
  the user; only a hung job method can keep it busy.
- `/reset` and `/config` cannot run while a job is active; stale-result
  generation logic is gone.
- Package/script/config methods remain unaware of the supervisor slot and
  worker runtime.
- Existing command behavior, package manager tests, and PTY behavior remain
  covered, with new supervisor tests for slot busy/completion/error handling.

## Non-goals

- No `/cancel` command or supervisor abort protocol.
- No queueing, concurrent jobs, or priority scheduler.
- No moving Lua VM/script execution off the event loop.
- No generic trait for every subsystem command; supervisor command adapters
  keep the per-command policy explicit.
- No automatic/periodic package checks or background update jobs.
- No change to package manifest/registry formats or Git semantics.

## Documentation follow-ups after implementation

- Update `plan/script-runtime.md` to remove `PackageJob`, generation, and
  wait/finish ownership from `ScriptedEngine`.
- Update `plan/package-management.md` to describe supervisor-owned background
  package execution.
- Update `plan/architecture-iter5.md` finding 1/5 status and `plan/backlog.md`
  B-120 links/status.
