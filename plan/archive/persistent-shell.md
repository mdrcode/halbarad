# Persistent Shell Lifecycle

**Status:** archived; implemented
**Last updated:** 2026-12-16
**Related:** `plan/archive/session-lifecycle.md`, `plan/architecture.md`, `plan/archive/shell-tick.md`,
`plan/backlog.md`

## Goal

Keep one `Shell` instance alive for the lifetime of a supervisor run. Shell
configuration changes and connection lifecycle changes become explicit shell
operations instead of destroying and recreating the shell.

This supersedes the "Shell recreation" section of
[`session-lifecycle.md`](session-lifecycle.md) while preserving its
user-visible guarantees:

- finished transcript remains in the terminal's native scrollback;
- `/config <path>` while disconnected applies new shell configuration;
- `/connect` and `/disconnect` update the active endpoint;
- engine, script host, and script lifecycle rules stay unchanged.

## Current problem

`Supervisor::run` currently reopens `S::open(...)` for every `ShellOutcome`
(`/config`, `/connect`, `/disconnect`). `first_shell` and `preserve_screen`
compensate for that reconstruction.

The loop currently uses reconstruction to do four jobs implicitly:

1. recreate the terminal renderer and shell state;
2. print the banner with the current `${endpoint}`;
3. call `ui.context_changed(...)` for the current context;
4. apply `pending_notices` before entering the event loop.

Reconstruction also discards transient UI state and requires
`PinnedRenderer::new_preserving_screen` to avoid clearing the visible screen.

## Target design

```mermaid
stateDiagram-v2
  [*] --> Running: Shell::open (once)
  Running --> Running: /config <path> (disconnected) -- apply_config
  Running --> Running: /connect or /disconnect -- reset_session + context_changed
  Running --> [*]: Quit / Ctrl-C / error -- finish (once)
```

### Single shell lifetime

- `Supervisor::run<S: Shell>` opens one shell before the lifecycle loop.
- `Supervisor::run` owns the shell across all `ShellOutcome` iterations.
- `Shell::finish` runs once on final exit, including error paths, rather than
  after each event-loop run.
- `first_shell` is removed.
- `preserve_screen` is removed from `Shell::open`, `ShellState::new`, and
  `ViewState::new`.

### Explicit shell operations

Names are provisional; the contract is:

```rust
pub trait Shell: ContextAware {
    fn open(
        endpoint: &str,
        config: ShellConfig,
        user_state: Option<UserStateHandle>,
    ) -> Result<Self, ShellError>;

    /// Apply non-connection shell configuration in place.
    fn apply_config(&mut self, config: ShellConfig) -> Result<(), ShellError>;

    /// Reset connection-scoped UI state for a new/disconnected endpoint.
    fn reset_session(&mut self, endpoint: &str) -> Result<(), ShellError>;

    fn finish(&mut self) -> Result<(), ShellError>;

    // Existing input, render, action, variable, busy, and persistence methods
    // remain unchanged.
}
```

The supervisor remains responsible for deciding which operation applies:

- Initial startup and `/config <path>` with a config-provided endpoint load all
  config scripts into a fresh target engine before connecting (see below).
- Bare `/config` only reports the currently loaded path (`Config: <path>`) or
  `no config loaded`; it performs no shell, engine, script, or session change.
- `/config <path>` while connected is rejected with
  `already connected to <endpoint>; disconnect first`; no shell operation runs.
- `/config <path>` while disconnected: `apply_config`, install a fresh engine,
  load all config scripts, then attempt connect when the document has an
  endpoint. On connect success, attach the connection, update endpoint/epoch,
  call `reset_session` and `context_changed`, then apply script-load notices.
  On connect failure, stay disconnected, report the connection error notice
  plus any script-load notices, skip session reset, banner, and context
  changes, and retain the prepared engine for a matching `/connect`.
- `/connect` while connected (bare or with any endpoint) is rejected with
  `already connected to <endpoint>; disconnect first`; no shell operation runs.
- `/connect <endpoint>` while disconnected: reuse the prepared engine only if
  it came from a failed config-endpoint connect for that same endpoint;
  otherwise install a fresh empty engine. On success, call `reset_session` and
  `context_changed`; on failure, leave the current engine unchanged.
- `/disconnect` while connected: `reset_session("disconnected")`,
  `context_changed`, and clear the engine association so the next `/connect`
  starts fresh.
- `/disconnect` while already disconnected: emit a `not connected` info notice
  and perform no shell operation (no `reset_session`, banner, draft clear,
  context change, or connection reset).

`Supervisor::run` keeps its outer `ShellOutcome` loop and re-enters
`event_loop::run` after each outcome for this change; ticker/latency ownership
stays in the event loop.

Pending notices are applied through the shell between event-loop runs, before
the next `event_loop::run`.

### Config scripts before connect

For initial startup and `/config` endpoint connections, load every config
script into the target engine before connecting:

- loading registers triggers, aliases, timers, and `gmcp.on_ready` callbacks
  before any connection event can be processed;
- fresh or disconnected engines have `gmcp_ready = false`, so `gmcp.on_ready`
  callbacks wait for the connection's `GmcpReady` event;
- if a config script calls raw `send_gmcp` during load with no active target
  connection, emit a warning notice and drop the action (matching config-load
  `send`); do not buffer it;
- when staging a new engine, check the target connection state, not an existing
  connection to the old endpoint;
- if the config endpoint connection fails, do not roll back config or script
  changes and do not reset the session or print a banner. Report the connection
  error notice, stay disconnected, and keep the prepared target engine (with
  scripts loaded) for a later `/connect`. The user can retry `/connect` or
  reload the config.

### Prepared engine and connection decoupling

- `/config` endpoint preparation may install an engine while disconnected:
  connection is absent, `engine_endpoint` is the prepared target,
  `session_endpoint` remains `"disconnected"`, and context remains disconnected.
- `/connect` to the prepared target reuses that engine's loaded scripts; a
  failed `/connect` to a different endpoint leaves the prepared engine
  unchanged.
- Changing the configured endpoint replaces the prior retained engine even if the
  new endpoint never connects.
- The engine tick epoch belongs to the installed engine: reset it when
  installing a new engine (startup, `/config <path>`, or `/connect` without a
  prepared engine), and preserve it when reusing a prepared config engine so
  script timer deadlines do not rewind.
- On failed config-endpoint connect, pending notice order is config/script-load
  notices first, then the connection-failure notice, with no banner or session
  reset.

## Config load versus session reset

`/config <path>` is rejected while connected, so a live session is never
reconfigured or reloaded by config. To apply another config file, `/disconnect`
first; `/config <path>` then installs a fresh engine and may reconnect using
the document's endpoint. Bare `/config` only reports the loaded config path.

### `apply_config` — non-disruptive shell update

Used when `/config <path>` is accepted while disconnected, before any
connection or session reset.

Update:

- `ShellConfig` and config-derived behavior (keymap, compound delimiter,
  completions, completion preview threshold, dock layout/order, input leaders,
  bindings/title, notification policy, banner template, help text);
- `ShellVars` subscription names. Preserve values for names still referenced;
  dropped names disappear; newly referenced names are repolled immediately by
  supervisor so they are present before the next render;
- `HelpPane` content when help lines change, preserving the open flag and
  clamping scroll into range; unchanged help content leaves the pane untouched;
- completion preview recomputed immediately for a non-empty composer;
- window title via the normal refresh path.

Preserve:

- active server prompt and pending prompt;
- input composer, selection, recall state, secret/character modes, and
  `PromptEchoPolicy`;
- live stream buffer and transcript/renderer state;
- readiness/busy state, notice queue, notification focus/sequence state, and
  help pane open/scroll state.

Do not reprint the banner on config load. Show the normal `Reloaded: <path>`
notice; the updated banner template applies the next time a banner is printed.

### `reset_session` — connection boundary

Used on endpoint change or disconnect. The renderer, terminal guard, committed
transcript, and shell-level config stay alive. `reset_session` runs this
sequence:

1. drain already-queued shell notices into history;
2. finish the active stream and commit any remaining lines to history (do not
   discard partial transcript);
3. clear the live dock, server prompt, and pending prompt;
4. update endpoint/status and refresh the window title;
5. print the configured banner once with the new `${endpoint}` value, preserving
   the existing `Connection: disconnected` / `Connection: <endpoint>` feedback;
6. leave supervisor `pending_notices` (e.g. `Reloaded:`) for the next render,
   so they appear after the banner.

Connection-scoped state reset:

- end secret and character modes;
- clear completion/preview state and history-navigation state;
- clear the composer draft (matching current reopen behavior);
- reset readiness and busy animation state.

Preserve:

- the live `PinnedRenderer` and its `history_end`;
- finished transcript already committed to native terminal scrollback;
- `last_transcript_blank` so transcript spacing remains continuous;
- shell-level help/config state (updated only by `apply_config`);
- `PromptEchoPolicy` and notification focus/sequence state.

## Context and history

`ContextTracker` remains supervisor-owned. After every successful endpoint
change or disconnect, supervisor calls `ui.context_changed(self.context.current())`
before the next event loop/input path.

`TerminalShell` keeps a cached `UserContext` only because
`record_submitted_line` needs the context synchronously. `context_changed`
continues to:

- update that cached context;
- clear in-memory input history and reset navigation;
- invalidate pending history loads via `history_generation`;
- start the asynchronous persisted-history reload through `UserStateHandle`.

The asynchronous generation check must stay; endpoint switches cannot apply a
history load started for the previous context.

## Renderer and scrollback preservation

The scrollback-preserving renderer stays intact:

- `PinnedRenderer` writes finished transcript into the terminal's normal screen
  and lets completed rows enter native scrollback;
- `PinnedRenderer::new` clears the visible screen once, at initial shell open;
- `history_end` remains accurate for the lifetime of the persistent renderer;
- `push_history`, `push_history_with_live`, `set_live`, and `clear_live` remain
  the only transcript/live-dock update paths.

Obsolete shell-recycle compensation is removed:

- `PinnedRenderer::new_preserving_screen`;
- its `preserving_constructor_does_not_clear_the_screen` test;
- the `preserve_screen` parameter/plumbing through `Shell`, `ShellState`, and
  `ViewState`;
- `Supervisor::first_shell`.

This is safe because there is no second renderer construction during a run. A
persistent renderer knows where committed history actually ends instead of
seeding `history_end = size.rows` and assuming visible rows are history.

On session boundaries, use the existing `clear_live`/stream finish paths rather
than clearing the screen. Finished transcript must not be overwritten or
re-emitted.

## Finalization and errors

- `Shell::finish` runs once on normal exit; propagate its error.
- On event-loop error, attempt `Shell::finish` and `connection.close()`
  best-effort, log secondary failures, and return the original error.
- Always call `UserStateService::shutdown` in `Supervisor::run`.
- `Shell::finish` still flushes pending notices, finishes any stream, clears the
  live dock, and writes the final newline.
- `TerminalGuard` remains entered for the whole shell lifetime and restores the
  terminal on drop.

## Out of scope

- Shrinking the `Shell` interface or moving persistence/history ownership out of
  `TerminalShell` (big-picture item #3).
- Changing `Engine`/`ScriptedEngine`/script lifecycle behavior.
- Changing the renderer's native-scrollback architecture.
- Adding a transport trait; `TelnetConnection` and `ConnectionSlot` remain
  concrete.

## Expected blast radius

| Area | Change |
|---|---|
| `crates/halbarad-supervisor/src/supervisor.rs` | Major: open once, remove `first_shell`, handle outcomes in place, apply config/reset/context/notices between loops, finish once. |
| `crates/halbarad-supervisor/src/scripts.rs` | Small: load config scripts before connect; warn and drop raw `SendGmcp` when no target connection. |
| `crates/halbarad-supervisor/src/event_loop.rs` | Small/none: still takes `&mut S: Shell`. |
| `crates/halbarad-shell/src/shell.rs` | Small: remove `preserve_screen`; add config/session lifecycle methods. |
| `crates/halbarad-shell/src/terminal.rs` | Medium: implement config/session lifecycle and one-shot finalization. |
| `crates/halbarad-shell/src/state.rs` + `state/view.rs` | Medium: in-place config updates, session reset, remove preserve-screen path. |
| `crates/halbarad-renderer/src/pinned.rs` | Small: delete `new_preserving_screen` and its test. |
| `crates/halbarad-shell/src/submit.rs` | Small: update `ShellState::new` test calls. |
| `tests/tui_pty.rs` | Review/update lifecycle, banner, transcript, and context-history tests. |
| Engine, script, connection, user-state, diagnostics crates | No production changes expected. |

## Verification plan

Shell/renderer unit tests:

- existing scrollback/history renderer tests continue to pass;
- `new_preserving_screen` test is removed with the method;
- add focused `ShellState` tests for `apply_config` preserving prompt/input
  and for `reset_session` clearing connection-scoped state while preserving
  transcript/renderer state;
- add a recording test `Shell` at the supervisor seam to assert open-once,
  `apply_config`/`reset_session` order, `context_changed` calls, notice order,
  and one-shot `finish`.

PTY lifecycle tests:

- no-endpoint startup -> `/connect` -> `/disconnect` shows the expected
  `Connection: ...` feedback without duplicate shell startup;
- `/disconnect` while already disconnected emits `not connected` without a
  banner reprint or shell/session reset;
- bare `/config` reports the loaded path or `no config loaded` without
  reloading, applying shell config, loading scripts, or resetting the session;
- `/config <path>` while connected is rejected with
  `already connected to <endpoint>; disconnect first` without applying config;
- `/connect` while connected is rejected for bare and arbitrary endpoints with
  the same notice and does not open another connection;
- `/config <path>` while disconnected updates config/title/help/scripts, installs
  a fresh engine, and can connect and reset the session;
- config-script load before connect defers `gmcp.on_ready` callbacks until
  `GmcpReady`, and raw top-level `send_gmcp` while disconnected produces a
  warning notice;
- config endpoint connection failure produces an error notice without a
  session reset or duplicate banner while retaining config and loaded scripts
  for a later `/connect`;
- prepared-engine `/connect` reuses loaded scripts and preserves its epoch;
- `/disconnect` followed by same-endpoint `/connect` starts a fresh empty VM
  and does not retain the prior engine's scripts;
- transcript/scrollback survives `/config`, `/connect`, and `/disconnect`;
- endpoint/character history switches remain asynchronous and preserve local
  input behavior.
