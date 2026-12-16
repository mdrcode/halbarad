# Persistent Shell Lifecycle

**Status:** implemented
**Last updated:** 2026-12-16
**Related:** `plan/session-lifecycle.md`, `plan/seams.md`, `plan/shell-tick.md`,
`plan/backlog.md`

## Goal

Keep one `Shell` instance alive for the lifetime of a supervisor run. Shell
configuration changes and connection lifecycle changes become explicit shell
operations instead of destroying and recreating the shell.

This supersedes the "Shell recreation" section of
[`session-lifecycle.md`](session-lifecycle.md) while preserving its
user-visible guarantees:

- finished transcript remains in the terminal's native scrollback;
- `/config` applies new shell configuration;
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
  Running --> Running: /config -- apply_config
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

- Initial startup and `/config` with a config-provided endpoint load all config
  scripts into the target engine before connecting (see below).
- `/config` while connected: `apply_config`, then reload config scripts on the
  active engine. If the loaded config document has an endpoint different from
  the active endpoint, keep the connection and emit an info notice:
  `already connected to <active>; this config references <configured>`.
- `/config` while disconnected with an endpoint: `apply_config`, load all config
  scripts into the target engine, install that prepared engine/script state,
  then attempt connect. Config and script changes are durable regardless of
  connect success. On connect success, attach the connection, update
  endpoint/epoch, call `reset_session` and `context_changed`, then apply
  script-load notices. On connect failure, stay disconnected, report the
  connection error notice plus any script-load notices, skip session reset,
  banner, and context changes, and retain the prepared engine for a later
  `/connect`.
- `/connect` to a new endpoint: `reset_session`, `context_changed`.
- `/disconnect` while connected: `reset_session("disconnected")`,
  `context_changed`.
- `/disconnect` while already disconnected: emit a `not connected` info notice
  and perform no shell operation (no `reset_session`, banner, draft clear,
  context change, or connection reset).
- Same-endpoint `/connect` while connected asks for no shell operation.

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
- when reloading scripts on an already-connected engine, `gmcp_ready` may be
  true, so `gmcp.on_ready` runs immediately and its `SendGmcp` actions go over
  the active connection;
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
- `/connect` to the prepared target reuses that engine; a failed `/connect` to a
  different endpoint leaves the current engine unchanged.
- Changing the configured endpoint replaces the prior retained engine even if the
  new endpoint never connects.
- The engine tick epoch belongs to the installed engine: reset it only when
  installing a new engine, never on same-engine reconnect, so script timer
  deadlines do not rewind.
- On failed config-endpoint connect, pending notice order is config/script-load
  notices first, then the connection-failure notice, with no banner or session
  reset.

## Config reload versus session reset

When `/config <path>` is used while connected and the document references a
different endpoint, apply the shell config and reload config scripts for the
active session, but do not switch connections. Emit the endpoint-mismatch notice
in addition to the normal config/script notices.

### `apply_config` — non-disruptive

Used for config-only reloads while the active session should continue.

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

Do not reprint the banner on a config-only reload. Show the normal
`Reloaded: <path>` notice; the updated banner template applies the next time a
banner is printed.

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
- `/config` reload updates config/title/help/scripts while keeping the active
  session alive and preserving prior transcript;
- `/config` while connected with a document endpoint differing from the active
  endpoint emits `already connected to <active>; this config references
  <configured>` while keeping the connection; matching or absent endpoints do
  not emit that notice;
- `/config` while disconnected can connect and reset the session;
- config-script load before connect defers `gmcp.on_ready` callbacks until
  `GmcpReady`, and raw top-level `send_gmcp` while disconnected produces a
  warning notice;
- config endpoint connection failure produces an error notice without a
  session reset or duplicate banner while retaining config and loaded scripts
  for a later `/connect`;
- prepared-engine `/connect` reuses loaded scripts, replaces prior retained
  engine on endpoint change even when connect fails, and same-engine reconnect
  does not rewind script timers;
- same-endpoint and different-endpoint `/connect` behavior remains unchanged;
- transcript/scrollback survives `/config`, `/connect`, and `/disconnect`;
- endpoint/character history switches remain asynchronous and preserve local
  input behavior.
