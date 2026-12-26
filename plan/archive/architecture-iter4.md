# Architecture Review — Iteration 4

**Status:** complete; archived. B-107, B-108, and smells #1/#3/#4/#5/#6 resolved; broader shell audit remains B-109
**Baseline:** review `4f8bd49`; updated `a7f64d616d`
**Related:** `plan/archive/architecture-iter3.md`, `plan/backlog.md`,
`plan/archive/session-lifecycle.md`

## Verdict

The core layering around `halbarad-transcript`, `halbarad-input`,
`halbarad-slash-commands`, and `halbarad-environment` is clean and acyclic. The
transcript ownership boundary is especially good: supervisor owns `Transcript`,
shell schedules commits, renderer only borrows it.

The original significant smells were on the **session/application boundary**:
transport vocabulary, UI/shell responsibilities, script command policy, terminal
lifecycle, and connection/VM lifecycle. All are resolved except the broader
shell responsibility audit tracked under **B-109**.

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
- **Protocol vocabulary split:** added transport-free `halbarad-protocol` for
  `ProtocolEvent`/`ServerPrompt`/`ServerLine`/`TerminalSize` and the protocol
  journal record seam; `halbarad-connection` is now only the async
  `TelnetConnection` adapter. Engine, shell, script, and diagnostics no longer
  depend on the async adapter (smell #1 resolved).
- **Session lifecycle coordinator:** added supervisor `SessionLifecycle`, owning
  endpoint, connection, journal, engine, and engine-clock start. Connect,
  disconnect, VM reset, engine replacement, and GMCP module sync are explicit
  transitions; callers request transitions instead of interleaving five side
  effects (smell #4 resolved).

## What holds up

- `halbarad-transcript` is a true leaf crate with zero dependencies.
- `halbarad-slash-commands` and `halbarad-environment` are isolated leaves.
- Dependency graph is acyclic; no shell↔engine or renderer↔supervisor cycles.
- Renderer no longer owns transcript state or retention.
- Engine-to-shell decoupling via `EngineAction` → `ShellAction` works, even
  though the mapping is mostly mechanical.
- Supervisor event loop is a simple single-owner loop rather than a
  channel/broker network.

## Significant smells

### 1. Resolved: sync vocabulary split into `halbarad-protocol`

`halbarad-protocol` now owns the transport-free synchronous vocabulary:
`ProtocolEvent`, `ServerPrompt`, `ServerLine`, `TerminalSize`, `Origin`,
exhaustive `ProtocolObservation`, `SessionStart`, `SessionEndReason`,
`SessionEndDetail`, and `ProtocolJournal`.

`halbarad-connection` now contains only `TelnetConnection` and depends on
`halbarad-protocol`/`halbarad-telnet`; it no longer re-exports a sibling crate.
`halbarad-engine`, `halbarad-script`, and `halbarad-shell` depend on
`halbarad-protocol` (and direct `halbarad-telnet` where needed), not on the async
adapter; diagnostics uses connection only in its end-to-end connection test.
Tokio/TCP is isolated to the connection adapter and supervisor/runtime crates.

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
- `halbarad-shell` no longer depends directly on `halbarad-user-state`,
  `halbarad-connection`, or Tokio; it uses shared types from `halbarad-protocol`.

**Impact:** the concrete persistence ownership leak is resolved. `ShellState`
size and the broader shell method surface remain tracked under **B-109**.

**Action:** persistence carve-out complete via layered `InputHistory` and
supervisor `HistoryCoordinator`; keep **B-109** open for the broader shell
responsibility audit.

### 3. Resolved: script command/file/UI policy moved out of `ScriptedEngine`

`ScriptedEngine` now returns typed outcomes and data (`ScriptLoadOutcome`,
`ScriptSummary`, `GlobalSnapshot`) instead of command notices or formatted
errors. VM loading/reloading, script listing, ordered loaded paths, global
inspection/clear, and lifecycle primitives remain in `halbarad-script`;
`/scripts` and `/globals` parsing, path display, notice/error wording, JSON
presentation, filesystem export policy, and reload-all orchestration live in
supervisor `script_commands.rs`.

`/scripts` and `/globals` are now app-owned commands dispatched by supervisor
before script aliases/engine input. `halbarad-script` no longer depends on
`halbarad-slash-commands`, and `CommandOwner::Script` is removed. Startup config
script loading still uses the typed load outcome and emits its lifecycle notice
at the supervisor boundary.

### 4. Resolved: connection/GMCP/VM lifecycle centralized in `SessionLifecycle`

`SessionLifecycle` (`crates/halbarad-supervisor/src/session.rs`) owns the
supervisor's endpoint, `ConnectionSlot`, protocol journal, `ScriptedEngine`, and
engine-clock start. It exposes explicit transitions for connect, disconnect,
quit cleanup, engine replacement, two-step VM reset, and GMCP module sync.

Connect pins handshake modules before resetting connection state, runs connect
hooks only after transport success, then resyncs modules; disconnect closes
transport and runs disconnect hooks/reset exactly once; VM reset uses a token so
config scripts or `/scripts reload-all` load between begin and finish while
still emitting one full `Supports.Set` after ready callbacks. The event loop
now has one flush helper that flushes input, syncs modules, and flushes GMCP,
replacing four repeated call-site sequences.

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
`ProtocolEvent` projection. `ServerOutputBuffer` still lives in
`halbarad-telnet`; relocate it with the vocabulary split in smell #1 only if
needed.

## Updated action plan

1. **Done** — Split sync connection/protocol vocabulary into
   `halbarad-protocol`; `halbarad-connection` is the async adapter only, and
   engine/shell/script/diagnostics no longer depend on it (smell #1 resolved).
2. **Done; B-109 remains open** — Moved user-state persistence/history
   ownership out of `Shell` with layered `InputHistory` and supervisor
   `HistoryCoordinator` (smell #2 concrete subset). Broader shell responsibility
   audit remains under B-109.
3. **Done** — Moved script command/file/UI policy out of `ScriptedEngine`
   into supervisor (`script_commands.rs`); script crate remains typed VM/API
   only (smell #3 resolved).
4. **Done** — Centralized connection/VM/GMCP lifecycle transitions in
   supervisor `SessionLifecycle` (smell #4 resolved).
5. **Done** — Moved terminal mode/input ownership and the crossterm backend
   into shell `terminal_session`; renderer is now a crossterm-free drawing sink
   (smell #5 resolved).

**B-107** and **B-108** are closed. **B-109** remains the umbrella audit for
shell responsibilities and overlaps with step 2.
