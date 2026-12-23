# Architecture Review — Iteration 4

**Status:** review complete; B-107, B-108, and smell #5 terminal ownership actioned; remaining plan below
**Baseline:** review `4f8bd49`; updated `a7f64d616d`
**Related:** `plan/archive/architecture-iter3.md`, `plan/backlog.md`,
`plan/archive/session-lifecycle.md`

## Verdict

The core layering around `halbarad-transcript`, `halbarad-input`,
`halbarad-command`, and `halbarad-environment` is clean and acyclic. The
transcript ownership boundary is especially good: supervisor owns `Transcript`,
shell schedules commits, renderer only borrows it.

The significant smells are on the **session/application boundary**: transport
vocabulary, UI/shell responsibilities, script command policy, and terminal
lifecycle are each accumulating multiple jobs.

## Completed since review

- **B-107:** removed `/gmcp`, `GmcpSession::set_module`, the unused
  `Core.Supports.Add`/`Remove` helpers, and last-GMCP-module engine/replay state;
  GMCP subscriptions remain host-owned.
- **B-108:** removed `StatusEvent`, `EngineAction::Status`,
  `ShellAction::Status`, shell status formatting, and `TelnetEngine::last_option`.
  Protocol/session telemetry now uses source-level tracing; malformed protocol
  and protocol errors emit warning traces, and protocol errors also emit user
  warning notices. Shell-local `${app_status}` remains for connection,
  prompt-echo, and secret-input UI state.
- **Diagnostics CLI cleanup:** removed `simulate` and duplicate `ReplaySource`
  engine projection, dropped transcript playback timing/raw-byte flags, and
  renamed `replay` to read-only `show`; smell #6 is resolved.
- **Terminal session ownership:** moved `TerminalGuard`, the crossterm
  `EventStream`, and the `CrosstermTerminal` output backend into shell's
  `terminal_session` module; `halbarad-renderer` is now a crossterm-free drawing
  sink (smell #5 resolved).

## What holds up

- `halbarad-transcript` is a true leaf crate with zero dependencies.
- `halbarad-command` and `halbarad-environment` are isolated leaves.
- Dependency graph is acyclic; no shell↔engine or renderer↔supervisor cycles.
- Renderer no longer owns transcript state or retention.
- Engine-to-shell decoupling via `EngineAction` → `ShellAction` works, even
  though the mapping is mostly mechanical.
- Supervisor event loop is a simple single-owner loop rather than a
  channel/broker network.

## Significant smells

### 1. Split sync vocabulary out of `halbarad-connection`

**Status: pending.** `halbarad-connection` currently combines the synchronous
event/protocol vocabulary with the async TCP/Telnet adapter. `halbarad-engine`
claims synchronous/no-I/O behavior but depends on `halbarad-connection`, pulling
in Tokio, `bytes`, TCP, and `TelnetConnection`; `halbarad-shell`,
`halbarad-script`, and `halbarad-diagnostics` also depend on it for event or
protocol types. `halbarad-connection/src/lib.rs` additionally re-exports
`halbarad-telnet` as `telnet`, so consumers reach protocol types through the
adapter crate. B-108 removed `StatusEvent`, but the remaining vocabulary still
lives in connection.

**Action:** split the synchronous connection/protocol/event vocabulary into a
transport-free crate (`halbarad-protocol`/`halbarad-events`; name TBD), keeping
`halbarad-connection` as the async adapter. Move `ConnectionEvent`, `ServerLine`,
`ServerPrompt`, `TerminalSize`, diagnostics protocol-emitter types, and the
Telnet protocol vocabulary arrangement; engine, shell, script, and diagnostics
depend on the vocabulary crate or directly on `halbarad-telnet`, not on the
async adapter. This is a behavior-preserving dependency cleanup.

### 2. `halbarad-shell` is an application kernel behind a UI trait

`Shell` has 15 methods spanning lifecycle, configuration, async input, rendering,
key handling, prompt echo, shell vars, busy ticking, and history updates
(`crates/halbarad-shell/src/shell.rs:14`). It has no user-state supertrait or
persistence methods.

`TerminalShell` owns a shell-owned `TerminalSession` (crossterm event stream plus
raw-mode/paste/focus guard) and uses the shell-owned `CrosstermTerminal` output
backend; it no longer owns a `UserStateHandle`, pending history futures,
`UserContext`, or a history generation. `ShellState` remains a large
orchestration layer, and the shell crate also owns config parsing, keymaps,
notifications, prompt state, and transcript scheduling.

Persistence now lives at the supervisor/user-state boundary:

- Supervisor owns `UserStateService`, `ContextTracker`, and `HistoryCoordinator`.
  Context transitions clear both shell history layers and enqueue one restored
  history snapshot; submitted lines are captured and recorded with their submit
  context; warnings are drained into notices.
- `InputHistory` layers synchronous live session submissions above an older
  restored persisted snapshot. Restoration has a single writer and fills in
  below without merging, generation checks, or navigation-index repair.
- `halbarad-shell` no longer depends directly on `halbarad-user-state` or Tokio
  (it still depends on `halbarad-connection` for shared terminal/session types).

**Impact:** the concrete persistence ownership leak is resolved. `ShellState`
size and the broader shell method surface remain tracked under **B-109**.

**Action:** persistence carve-out complete via layered `InputHistory` and
supervisor `HistoryCoordinator`; keep **B-109** open for the broader shell
responsibility audit.

### 3. `ScriptedEngine` owns command policy, file I/O, and user-facing formatting

`ScriptedEngine` is supposed to be an engine decorator with a Luau host, but
`crates/halbarad-script/src/engine.rs` (1,740 lines) also owns:

- `/scripts` and `/globals` parsing and dispatch (`:525`)
- user-facing notice/error formatting
- display-path shortening against cwd
- filesystem export with create-new/error cleanup in `globals_export` (`:467`)
- reload-all lifecycle orchestration and script notice strings

The actual host is 3,516 lines (`crates/halbarad-script/src/host.rs`), so
scripting already carries a lot of complexity.

**Impact:** command UX, filesystem policy, and presentation wording cannot change
without touching the scripting/VM crate; the script layer is no longer just an
event/action decorator. It also makes the script crate depend on
`halbarad-command`, `halbarad-engine`, and `halbarad-connection`.

**Action:** keep `ScriptHost`/`ScriptedEngine` focused on VM lifecycle,
rules/timers, output mutation, and script event/action translation. Move
slash-command parsing/export policy and user-facing strings into a supervisor/app
command service; return typed outcomes instead of formatted notices.

### 4. Connection/GMCP/VM lifecycle is an implicit state machine spread across three components

The supervisor manually sequences lifecycle calls across `ScriptedEngine`,
`TelnetEngine`, and `ConnectionSlot` in several paths:

- `engine.gmcp_modules()` → `connection.connect(...)` →
  `engine.connection_connected()` →
  `connection.set_gmcp_modules(engine.gmcp_modules())` in build, `/connect`, and
  `/config` paths (`crates/halbarad-supervisor/src/supervisor.rs:96`, `:153`,
  `:281`).
- `reset_vm()` returns a bool, then the supervisor separately calls
  `activate_connected_gmcp()` and reapplies connection modules.
- The event loop repeats `connection.set_gmcp_modules(engine.gmcp_modules())`
  after tick, input, and connection actions
  (`crates/halbarad-supervisor/src/event_loop.rs:51`, `:89`, `:107`, `:196`).
- Script host separately tracks `connection_connected`, GMCP ready, cached raw
  GMCP, and desired modules.

**Impact:** lifecycle correctness depends on callers remembering the right
sequence and order; new lifecycle paths are easy to get subtly wrong. This is
already visible complexity in the recent VM/GMCP work.

**Action:** centralize session/connection transitions in one lifecycle
coordinator (or explicit transition method) that owns:

- VM generation/reset
- connection open/close
- effective GMCP module recomputation and handshake update
- script connection-hook activation

Callers should request a transition, not manually interleave five side effects.

### 5. Resolved: terminal session ownership moved to shell

`crates/halbarad-shell/src/terminal_session.rs` now owns the crossterm
`EventStream`, `TerminalSession` guard (raw mode, bracketed paste, focus
tracking), and the `CrosstermTerminal` output backend. `halbarad-renderer`
retains only the `Terminal` output trait, `Size`, and drawing primitives; its
crossterm dependency is gone.

**Impact:** renderer is now honestly a drawing sink; terminal mode and input
ownership have one shell-owned home for future overlays or alternate backends.
`TerminalShell` itself remains concrete; extracting a headless session trait can
wait for a real test/frontend requirement.

### 6. Resolved: diagnostics replay projection duplication

`src/diagnostics/replay.rs` (`ReplaySource`, `render_engine`, and `simulate`) was
deleted. `diagnostics show` only reads the logical journal and reconstructs a
transcript with `ServerOutputBuffer`; it does not run the engine or duplicate
`ConnectionEvent` projection. `ServerOutputBuffer` still lives in
`halbarad-telnet`; relocate it with the vocabulary split in smell #1 only if
needed.

## Updated action plan

1. **Pending** — Split sync connection/protocol vocabulary out of
   `halbarad-connection` into a transport-free crate (smell #1). Leave
   `halbarad-connection` as the async adapter; move event/Telnet/diagnostics
   protocol vocabulary and decouple engine, shell, script, and diagnostics from
   Tokio/TCP. `StatusEvent` is already removed by B-108.
2. **Done; B-109 remains open** — Moved user-state persistence/history
   ownership out of `Shell` with layered `InputHistory` and supervisor
   `HistoryCoordinator` (smell #2 concrete subset). Broader shell responsibility
   audit remains under B-109.
3. **Pending** — Move script command/file policy out of `ScriptedEngine`
   (smell #3). Do this before the lifecycle refactor.
4. **Pending; /gmcp decision done** — Centralize connection/VM/GMCP lifecycle
   transitions (smell #4). Unblocked; preserve current lifecycle behavior with
   regression coverage.
5. **Done** — Moved terminal mode/input ownership and the crossterm backend
   into shell `terminal_session`; renderer is now a crossterm-free drawing sink
   (smell #5 resolved).

**B-107** and **B-108** are closed. **B-109** remains the umbrella audit for
shell responsibilities and overlaps with step 2. The vocabulary-vs-adapter split
(step 1) and script command-policy boundary remain the main smells not captured
as standalone backlog items.
