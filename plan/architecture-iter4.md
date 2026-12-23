# Architecture Review — Iteration 4

**Status:** complete; findings not yet scheduled  
**Baseline:** `4f8bd49`  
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

### 1. `halbarad-connection` is a shared-core crate, not just a transport adapter

`halbarad-engine` claims to be synchronous with no I/O or async, but depends on
`halbarad-connection`, which brings in Tokio, `bytes`, TCP, and the async
`TelnetConnection` (`crates/halbarad-engine/src/traits.rs:3`,
`crates/halbarad-engine/Cargo.toml`).

`halbarad-shell` also depends on `halbarad-connection` only for data vocabulary
(`ServerLine`, `ServerPrompt`, `StatusEvent`, `TerminalSize`) — see
`crates/halbarad-shell/src/actions.rs:1`. It does not use the connection adapter.

Other symptoms:

- `StatusEvent` lives in `halbarad-connection/src/status.rs` even though the
  connection adapter never produces it; engine produces it and shell formats it.
  Already noted by **B-108**.
- `halbarad-connection/src/lib.rs` re-exports all of `halbarad-telnet` as
  `telnet`, so engine and the binary reach through connection for protocol types
  (`halbarad_connection::telnet::...`) instead of depending directly on the
  protocol core.
- `halbarad-diagnostics` depends on both connection and telnet for protocol-event
  vocabulary.

**Impact:** transport changes pull in engine/shell/script/diagnostics; engine and
shell cannot be reused with another transport or headlessly without transitively
depending on Tokio/TCP; vocabulary ownership is unclear.

**Action:** split a sync `halbarad-protocol`/`halbarad-events` vocabulary crate
containing connection/event/status/protocol-emitter types and Telnet protocol
vocabulary. Keep `halbarad-connection` as the async TCP adapter depending on it.
Engine and shell depend on the vocabulary crate, not the async adapter. This is
the highest-leverage dependency cleanup.

### 2. `halbarad-shell` is an application kernel behind a UI trait

`Shell` has 16 methods spanning lifecycle, configuration, async input, rendering,
key handling, prompt echo, shell vars, busy ticking, and user-state persistence
(`crates/halbarad-shell/src/shell.rs:15`).

`TerminalShell` owns crossterm `EventStream`, renderer/terminal guard,
`UserStateHandle`, pending history futures, user context, and history generation
(`crates/halbarad-shell/src/terminal.rs:28`). `ShellState` is 1,107 lines, and the
shell crate also owns config parsing, keymaps, notifications, prompt state, and
transcript scheduling.

Persistence is split awkwardly across layers:

- Supervisor owns `UserStateService` and `ContextTracker`, constructs
  `SubmittedLine`, then hands it back to the shell to record.
- The comment in `crates/halbarad-supervisor/src/event_loop.rs:175` explicitly
  calls this a “Minor interface smell”.
- The shell also directly fetches history (`recent_raw_history`) and drains
  persistence warnings (`crates/halbarad-shell/src/terminal.rs:214`, `:248`).

The shell crate also pulls in `halbarad-user-state` (and therefore SeaORM/SQLite/
migrations) plus `halbarad-connection` (Tokio/TCP) into the UI layer.

**Impact:** nearly every feature touches the `Shell` trait, fake shells,
`TerminalShell`, and `ShellState`; persistence policy is owned half by supervisor
and half by shell.

**Action:** at minimum, move submitted-line recording, history loading, and
warning delivery into the supervisor/user-state boundary; shell should emit
input/outcome events and accept history updates. **B-109** tracks the broader
shell responsibility audit, but this persistence carve-out is the concrete
high-value part.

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

### 5. Terminal lifecycle is split between renderer and shell

`TerminalGuard` — raw mode, bracketed paste, focus tracking — lives in
`halbarad-renderer/src/lifecycle.rs:11`. The shell owns crossterm `EventStream`
directly (`crates/halbarad-shell/src/terminal.rs:6`, `:30`), while the renderer’s
`Terminal` trait is only an output sink
(`crates/halbarad-renderer/src/traits.rs:5`).

So the renderer crate owns process terminal mode, while the shell owns terminal
input and both crates depend on crossterm.

**Impact:** headless/mock shell tests cannot exercise `TerminalShell` without
real terminal behavior; alternate-screen overlays or platform terminal
differences will require coordination across two crates; the renderer boundary is
not actually “just output.”

**Action:** move raw-mode/terminal-mode/input ownership into a terminal session
boundary owned by shell/app, leaving renderer as a drawing sink. This is lower
priority than the dependency and shell issues, but it will become painful as
overlays arrive.

### 6. Diagnostics replay duplicates the connection’s session-output projection

`src/diagnostics/replay.rs:139` defines `ReplaySource`, which reimplements
projection from stored protocol events to
`ConnectionEvent`/`ServerLine`/`ServerPrompt` using `ServerOutputBuffer`, charset
changes, GA handling, and GMCP parsing. That mirrors logic already in
`halbarad-connection/src/adapter.rs`.

Also, `ServerOutputBuffer` — a 659-line prompt/cell-grid emulator with SGR, CSI
cursor movement, and grapheme widths — lives in `halbarad-telnet`, the low-level
synchronous protocol crate.

**Impact:** replay can drift from live behavior when prompt/charset/event handling
changes; protocol crate owns MUD presentation semantics; `ServerLine`/
`ServerPrompt` types are duplicated between `halbarad-telnet` and
`halbarad-connection`.

**Action:** extract a transport-neutral session-output projector used by both
`TelnetConnection` and diagnostics replay, with one shared
`ServerLine`/`ServerPrompt` vocabulary. This naturally fits the vocabulary split
in smell #1.

## Suggested priority

1. Split shared event/protocol vocabulary from the async connection adapter.
2. Move user-state persistence/history ownership out of `Shell`.
3. Move script command/file policy out of `ScriptedEngine`.
4. Centralize connection/VM/GMCP lifecycle transitions.
5. Move terminal mode/input ownership out of `halbarad-renderer`.
6. Consolidate prompt/session-output projection and diagnostics replay.

**B-108** (StatusEvent ownership) and **B-109** (shell responsibilities) already
overlap with #1 and #2; the vocabulary-vs-adapter split and script command-policy
boundary are the main smells not clearly captured as standalone work.
