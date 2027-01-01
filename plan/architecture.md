# Architecture

**Status:** design accepted; main-screen shell boundaries implemented
**Last updated:** 2026-12-31
**Implementation:** `crates/halbarad-supervisor`, `crates/halbarad-config`,
`crates/halbarad-shell`, `crates/halbarad-engine`, `crates/halbarad-script`,
`crates/halbarad-tui`, `crates/halbarad-transcript`,
`crates/halbarad-input`, `crates/halbarad-text`, `crates/halbarad-telnet`,
`crates/halbarad-protocol`, `crates/halbarad-connection`,
`crates/halbarad-user-state`,
`crates/halbarad-diagnostics`, `crates/halbarad-package`,
`crates/halbarad-slash-commands`, root `src/`
**Related:** `plan/archive/architecture-iter1.md` (AQ-11), `plan/backlog.md`,
`plan/archive/the-spine.md`, `plan/archive/session-lifecycle.md`,
`plan/archive/shell-variables.md`, `plan/archive/shell-tick.md`,
`plan/archive/terminal-notifications.md`, `plan/script-runtime.md`

## Verdict

Build a **main-screen, scrollback-preserving renderer** directly on crossterm.
Do not use ratatui as the primary shell. The terminal owns the displayed history
and native scrollback; the app owns a live dock, a small live tail, and a
bounded logical transcript for replay and query.

The Pi model is the target. It is **not** immediate mode. pi-tui is a retained
component tree with line-level differential rendering. The important distinction
is screen ownership, not retained vs. immediate.

## What the pi screenshots show

- Displayed history sits in the terminal’s normal screen/scrollback; there is no
  fullscreen border or app-owned scrollback.
- The composer and status bar are a live dock pinned to the bottom. The composer
  can grow/shrink; finished transcript above it is not overwritten.
- The second screenshot’s tabbed Files/Models/Chat/Git/MCP/SSH/Secrets pane is a
  **dock/HUD or layer**, not transcript history. It consumes live rows. Large
  versions should become a temporary alternate-screen overlay.
- Native terminal selection, search, copy, and scrolling remain available.

## Terminology

- **Main screen / inline mode / native scrollback** — app writes to the normal
  terminal buffer; finished output becomes terminal scrollback.
- **Alternate screen buffer** — app owns a second screen (`smcup`/`rmcup`);
  typically no native scrollback.
- **Immediate-mode rendering** — rebuild and paint the whole frame from state on
  each draw. ratatui is this style. It does not imply a fixed redraw rate.
- **Retained-mode rendering** — persistent component tree with cached render
  output, painted differentially. pi-tui uses this.
- **Raw mode** — input mode only; unrelated to screen ownership.
- **Differential rendering** — compare the new frame/rows to the previous frame
  and rewrite only changed rows.
- **Synchronized output** — `CSI ?2026h`/`CSI ?2026l`, buffering a frame so the
  terminal presents it atomically.
- **Dock** — live bottom chrome (composer, status, help/HUD).
- **Live tail** — active streaming output not yet settled into history.
- **History/commit frontier** — ordered finished rows that have been written to
  native scrollback exactly once.
- **Logical transcript** — app-owned finished logical lines retained in memory
  as committed, before terminal-width wrapping; bounded by
  `UserConfig.lines_transcript_memory` (TOML `lines_transcript_memory`, default
  100,000).
- **Resize replay window** — newest `UserConfig.lines_replay_resize` logical
  transcript lines (default 5,000) re-emitted after a resize; wrapping may
  produce more terminal rows than this count.

## Research findings

### pi-tui

Sources:
[pi-tui README](https://github.com/earendil-works/pi/blob/main/packages/tui/README.md),
[pi renderer write-up](https://mariozechner.at/posts/2025-11-30-pi-coding-agent/).

- Two renderers: `TuiMainScreen` (normal buffer, native scrollback) and
  `TuiAltScreen` (fixed viewport, app-owned scrollback).
- The coding agent uses the main screen.
- Retained mode: components are persistent objects with cached `render(width)`
  output.
- Differential rendering: compare rendered lines to the last frame; rewrite only
  what changed. Synchronized output prevents flicker.
- Resize is the hard edge: content above the visible viewport cannot be rewritten.
  pi’s simpler renderer clears/re-renders on width changes.
- The write-up explicitly rejects full-screen ownership for this kind of linear,
  terminal-native application because it loses native scroll/search/selection.

### oh-my-pi

Sources:
[renderer contract](https://github.com/can1357/oh-my-pi/blob/main/docs/tui-core-renderer.md),
[runtime internals](https://github.com/can1357/oh-my-pi/blob/main/docs/tui-runtime-internals.md).

- Three regions: `main` transcript, `dock` live chrome, `layer` overlays.
- Finished nodes retire into terminal scrollback exactly once.
- Explicit history batches, commit frontier, viewport allocation, stable
  streaming heads, replay after display loss/width change, and resize policies.
- Fullscreen is optional; inline is the normal shape. Large overlays use the
  alternate screen temporarily.
- Complexity is real: tall live panels below transcript have clipped rows that
  never reached scrollback ([#12735](https://github.com/can1357/oh-my-pi/issues/12735),
  [#17423](https://github.com/can1357/oh-my-pi/issues/17423)); resize-scrollback
  changes were startup-only ([#20845](https://github.com/can1357/oh-my-pi/issues/20845)).
  Our help pane must not repeat these failures.

### Landscape

Sources:
[How Coding Agents Draw Their Input Box](https://nohzafk.github.io/posts/2026-09-28-how-coding-agents-draw-the-input-box),
[Signature Flicker](https://steipete.me/posts/2025/signature-flicker).

- Claude Code, Gemini CLI, Codex, and pi keep the main screen. Claude/Gemini tried
  or considered alternate screen and moved back.
- Alternate screen buys smoother app-owned redraw but loses native find/selection;
  users notice.
- Codex uses a scroll region plus insert-above (DECSTBM). It preserves scrollback
  but has known Zellij/ConPTY history loss and difficult resize behavior.
  ratatui’s `Viewport::Inline` is the supported form of this design.
- The editor and the renderer are separate problems. Multi-line editing, paste,
  completion, and selection are editor work; flicker/lost history/resize are
  renderer work.

## Architecture

```mermaid
flowchart TB
  Server[Server / AI stream] --> Tail[Live tail]
  Tail -->|settle| History[Transcript history]
  History -->|append once| Scrollback[(Terminal native scrollback)]
  Tail -->|differential| Viewport[Live viewport]
  Dock[Dock: composer, status, help] --> Viewport
  Overlay[Large help/search overlay] --> Alt[(Temporary alternate screen)]
```

### Regions

1. **Transcript/history** — append-only, written once to the main screen.
2. **Live tail** — active streaming output; redrawable; settles into history.
3. **Dock** — composer, status, optional help/HUD; dynamic height.
4. **Layers** — large temporary overlays on the alternate screen.

### Core invariant

**Finished history rows must be committed to native scrollback before dock
growth can hide them.** A dock or help pane must never consume live transcript
rows and drop them from both the screen and scrollback.

### App-owned logical transcript

Terminal scrollback is the user-facing history, but it is not queryable by the
app. The supervisor owns the live bounded `Transcript` from
`halbarad-transcript`: finished typed `TranscriptLine`s as committed, before
width wrapping, with monotonic `LineId`s and wall-clock binding timestamps.
Retention is bounded by `UserConfig.lines_transcript_memory` (TOML
`lines_transcript_memory`, default 100,000 logical lines), with oldest-first
eviction. Lines retain their semantic `LineKind`,
SGR/OSC sequences, and binding metadata so replay and future readers can query
them. The live dock, stream partials, and secret input are never part of the
transcript. Individual lines over 10,000 bytes are truncated at shell ingestion
using a byte fast path and token/grapheme-aware slow path.

The shell is the single presentation commit scheduler. It commits typed lines
to a borrowed `&mut Transcript` before presentation, then composes the dock and
calls `Renderer::render(&Transcript, dock, cursor)`. The renderer never
owns or mutates the transcript: it catches up any retained lines after its
projection cursor and replays retained history when a resize is pending. On a
terminal size
change, the renderer defers work until the next render,
then clears the viewport and scrollback (`CSI 3J`), replays at most the newest
`UserConfig.lines_replay_resize` retained transcript lines (default 5,000) at
the new width, and redraws the dock and cursor in one synchronized frame. Each
logical line may wrap into multiple terminal rows, so replay can emit more than
`lines_replay_resize` rows. Older retained transcript lines remain available to
supervisor-side query/snapshot access and future consumers but are not written
back into terminal scrollback after a resize. This intentionally drops terminal
scrollback that predates Halbarad; the transcript survives `/connect`,
`/disconnect`, and `/reset` for the lifetime of the app.

Both limits are startup-only `UserConfig` values; packages cannot override them.

**No resize, no scrollback clear.** `CSI 3J` is emitted only by deferred resize
replay. If the terminal dimensions never change, history output and transcript
retention remain append-only: pre-launch and session scrollback stay intact for
the lifetime of the shell, and a resize event reporting unchanged dimensions is
a no-op.

## Options considered

### A. Main-screen differential renderer — recommended

- Retained dock/live-tail rows, line-level diffing, synchronized output.
- Append settled rows above the dock; no alternate screen in normal play.
- Full control over the Pi-like UX.
- More code than ratatui; resize must be designed explicitly.

### B. Main-screen scroll region + insert-above

- Codex design; ratatui inline viewport is a shortcut.
- Risks: mux/ConPTY scrollback loss, cursor artifacts, resize replays.

### C. Alternate-screen TUI

- Simpler redraw and layout; loses native scrollback/find/selection.
- Rejected for normal play; reserved for temporary fullscreen overlays.

### D. Hybrid

- A plus temporary alternate-screen layers for large help/search.
- Likely final shape.

## Current boundaries

- `halbarad-transcript` owns the std-only logical transcript model:
  `TranscriptLine`, `LineKind`, `NoticeLevel`, `LineId`, `Timestamp`,
  `Annotation`, `AnnotationValue`, `AnnotationRender`, `Transcript`,
  `BindError`, `TranscriptLimitError`, and `DEFAULT_TRANSCRIPT_MAX_LINES`.
  `Transcript` handles binding/rejection, single/batch commit, retention limits
  with oldest-first eviction, line iteration, and cloning. It has no
  renderer/shell/terminal dependencies.
- `halbarad-text` owns pure text and ANSI primitives: display width and
  grapheme helpers, ANSI tokenization/stripping/SGR state, width and byte
  truncation, width wrapping, and logical line splitting. It has no workspace
  dependencies and is shared by input, TUI, shell, telnet, script, and
  diagnostics.
- `halbarad-input` owns editable input state: `InputModel` (composer, history,
  completion, recall provenance, and input interaction policy), submitted
  `InputLine`/`InputLineFragment` DTOs with compound splitting, editing
  operations, and undo/redo. It uses `halbarad-text` for display width,
  wrapping, and ANSI-aware text measurement and does not depend on renderer,
  shell, engine, connection, or app.
- `halbarad-tui` owns the terminal UI substrate: the main-screen drawing
  primitives (`TerminalSurface` output trait, `Size`, `Renderer`, fixed bottom
  dock, history accounting, native scrollback, resize replay window and deferred
  replay, synchronized-output constants, `HelpPane`, and the dock rendering
  contract `DockContent`, `DockLayout`, `DockOrder`, `DockSlot`, `DockView`,
  `render_dock`) plus the crossterm terminal backend (`TerminalSession`,
  `CrosstermSession`, `CrosstermSurface`, and event/key type re-exports). The
  drawing layer stays backend-agnostic and consumes borrowed
  `TranscriptLine`s/`Transcript` for display and replay but owns no transcript
  storage or retention limits. Alternate-screen overlays are not implemented
  (B-010).
- `halbarad-shell` owns `Shell` and `TerminalShell`, shell state, prompt
  tracking and echo, secret/character mode lifecycle, keymap, character-mode
  encoding, submission orchestration, `ShellInput`, `OutputLineBuffer`,
  notification policy/OSC encoding, typed line commit scheduling through a
  borrowed `&mut Transcript`, and presentation actions (`ShellAction`,
  `Notice`). Notices commit immediately as `ClientNotice` transcript lines in
  action order, independent of script partial-output buffering. It consumes
  `halbarad-protocol` for prompt/line/size types, `halbarad-input`,
  `halbarad-transcript`, `halbarad-text`, and `halbarad-tui`; it does not
  depend directly on crossterm, `halbarad-engine`, or `halbarad-connection`.
  The supervisor translates engine actions into shell actions (B-083).
- `halbarad-supervisor` is the composition root, holding long-lived subsystem
  objects and dispatching to them without owning their internal state machines.
  It owns the live `Transcript`: `supervisor.rs` outer shell lifecycle,
  transcript ownership, startup notices, borrowed `&UserConfig` / `&mut
  RuntimeConfig`, and `SupervisorOptions`; `event_loop.rs` inner
  input/tick/connection/package
  completion loop; `session.rs` connection/endpoint/journal, the
  `ScriptedEngine<TelnetEngine>` facade, and VM-reset lifecycle; `history.rs`
  context-keyed history load/record coordination; `actions.rs`
  engine-to-shell translation; `commands.rs` submission and app command
  dispatch, with script/global handlers in `script_commands.rs`, package
  handlers in `package_commands.rs`, and package outcome formatting in
  `package_output.rs`; `connection.rs` transport switching;
  `scripts.rs` config-load action routing; `help.rs` help/completion metadata;
  and the notice/outcome/latency helpers. The event loop drives
  `EngineEvent::Tick`, package job completions, shell-variable polling, and the
  transcript borrow passed to shell/renderer operations.
- `halbarad-config` owns the two config levels: immutable `UserConfig`
  (startup scripts, transcript/resize limits, and notification policy) and
  mutable `RuntimeConfig` (shell bindings, dock, banner, compound delimiter,
  keymap, and derived help/completions). Top-level TOML keys are parsed through
  `ConfigNode` definitions with explicit user/runtime node lists; package
  runtime settings parse into typed `RuntimeOverrides` before merging.
  `halbarad-shell` depends on it for the runtime shell config, keymap, and
  notification types; `halbarad-config` has no dependency on package, script, or
  supervisor crates.
- The binary app (`src/`) owns CLI bootstrap and TOML loading into
  `UserConfig`/`RuntimeConfig` (`src/main.rs`), diagnostics
  CLI/formatting (`src/diagnostics/`), and tracing/log initialization
  (`src/telemetry.rs`).
- `halbarad-engine` owns `TelnetEngine`, Telnet session policy: readiness,
  ECHO/SGA, prompt/secret/character-mode policy, GMCP lifecycle (ready/disabled
  state, `Core.KeepAlive` and `Core.Goodbye`), MSDP/MSSP parsing and logging,
  and the engine-owned `/password` command. Character identity is script-owned
  through `EngineAction::SetCharacter`/`ClearCharacter`, not inferred from GMCP
  or other server payloads. Gameplay semantics live in Lua scripts (B-073).
- `halbarad-slash-commands` is the pure slash-command vocabulary crate. It owns
  command names, argument shapes, descriptions, App/Engine ownership, and
  parsing (`Command`, `PackageCommand`) without depending on
  engine, script, or supervisor crates. Command execution lives in the
  supervisor so there is one application dispatch layer.
- `halbarad-telnet` owns the synchronous Telnet protocol core: incremental
  codec/IAC parsing, option vocabulary and stateful `TelnetSession`
  negotiation, NAWS/TTYPE, GMCP registry/handshake and payload helpers,
  MSDP/MSSP payload parsing, MCCP2/3, CHARSET, prompt assembly
  (`ServerOutputBuffer`), and raw subnegotiation. It consumes `halbarad-text`
  and has no socket or async dependency.
- `halbarad-protocol` owns the transport-free synchronous session and protocol
  vocabulary: `ProtocolEvent` (`ServerPrompt`, `ServerLine`, `Ready`, `Echo`,
  `Gmcp`, `GmcpReady`, `GmcpDisabled`, `Charset`, `Compression`,
  `ProtocolError`, `Subnegotiation`), `TerminalSize`, and the protocol journal
  record/journal seam (`Origin`, exhaustive `ProtocolObservation`, `SessionStart`,
  `SessionEndReason`, `SessionEndDetail`, `ProtocolJournal`). It consumes
  `halbarad-telnet` for Telnet/encoding vocabulary and GMCP payload decoding,
  has no async/socket dependency, and re-exports no sibling crates.
- `halbarad-connection` owns only `TelnetConnection`, the async TCP/Telnet
  adapter: socket I/O, prompt/line assembly, MCCP3 framing, protocol-journal
  recording, and the async transport API. It consumes `halbarad-telnet` and
  `halbarad-protocol`.
- `halbarad-package` owns package storage and domain logic: registry parsing,
  manifest validation, in-place package manifest application to
  `RuntimeConfig`, Git fetching, immutable store materialization, and package
  manager mutations. It does not depend on the script engine or own runtime
  script state; storage/Git layers report domain errors without
  slash-command UX strings.
- `halbarad-script` owns the Luau VM/host, `ScriptedEngine`, and the embedded
  package runtime: triggers, aliases, timers, GMCP callbacks and
  desired-module registry, connection, user-context, completion Lua APIs, rule
  matching, output mutation, package command prepare/apply boundaries, and
  package lifecycle transitions. `host.rs` owns VM/host
  state, script loading, callback timeouts, actions, globals, and shell-variable
  reads; `host/api.rs` installs the Lua API tables and rules/timers, including
  `context.set_character`/`clear_character` and ambient
  `context.annotate`/`clear_annotation`; `host/changes.rs` owns sequential
  script-set changes; `host/gmcp.rs` owns protocol default baseline and script
  desired specs, cache seeding, ready transitions, and `Core.Supports.Set`
  emission; `host/json.rs`
  owns budgeted Lua/JSON conversion; `outcome.rs` owns script-load
  outcomes and batch change inputs, while `engine.rs` owns action mapping;
  `packages.rs` exposes opaque package preparation/apply inputs, while
  `packages/operations.rs`, `packages/result.rs`, and `packages/state.rs` hold
  execution, structured outcome, and load-state helpers, and `ScriptedEngine`
  owns the package manager and runtime load state. The supervisor composes
  `ScriptedEngine<TelnetEngine>` and owns the singleton background job slot and
  completion wakeups.
- `halbarad-user-state` owns the user-state SQLite/SeaORM database, migrations,
  `UserStateService`/`UserStateHandle` async runtime, `UserContext`/
  `ContextTracker`, and durable context-keyed (endpoint/character) input
  history with fragments and expansions. Script-originated character updates
  arrive as `EngineAction::SetCharacter`/`ClearCharacter` and are applied only
  by the supervisor; disconnect, connection loss, endpoint changes, and VM
  resets clear the active character.
- `halbarad-diagnostics` owns the protocol-event journal, queue/writer,
  migrations, retention, replay reads, and diagnostics config; the binary app
  owns the CLI/formatting/replay commands in `src/diagnostics/`.
- `halbarad-config` owns user/runtime configuration plus Halbarad
  environment-variable and `directories`-crate path resolution for diagnostics,
  home, and logs, with shared SQLite storage and private-file helpers.
- Normal no-endpoint startup is disconnected. `SessionLifecycle` owns the
  active endpoint, `ConnectionSlot`, `ScriptedEngine<TelnetEngine>`, journal,
  and start clock;
  `ConnectionSlot` holds `Option<Box<TelnetConnection>>` directly with no
  in-memory production transport. Startup connection failures become
  notices and leave the shell running and disconnected; `/disconnect` and
  connection loss reset the shell session without ending the shell.
- `ServerOutputBuffer` in `halbarad-telnet` owns prompt replacement, cursor/cell
  grid handling, grapheme width, and prompt generations; the shell applies
  `/prompt-echo inline|separate|off` and commits live prompts by generation.
- Secret/character modes, stream buffering, `Notice` routing, and
  shell-variable polling are covered by their feature plans and
  [session lifecycle](archive/session-lifecycle.md); this document owns the stable
  layout and ownership boundaries above.

## Current limitations

- Terminal-owned history reflow during resize remains terminal-specific; the
  dock redraws at the new bottom and scrolls history as needed.
- Styling is ANSI SGR plus OSC 8 hyperlink pass-through; Markdown styling is
  not planned (B-020, abandoned). Clipboard copy remains terminal-native.
- Help is a generic scrolling line list; overlays/tabbed panels are deferred
  (B-010).
- Telnet extension support covers GMCP/MSDP/MSSP, MCCP2/3, CHARSET, and raw
  pass-through; MXP/MSP/ZMP/LINEMODE are not implemented (B-006). The remaining
  options (`Binary`, `Status`, `TimingMark`, `EndOfRecord`, `Environment`, plus
  the unimplemented extension options above) exist only as protocol vocabulary
  entries without negotiation behavior.
- Secret input masks and zeroizes locally, but a server that ignores ECHO
  negotiation can still echo secrets.
- Compatibility combines an automated termlens PTY baseline with native
  terminal checks; see `runbook/compatibility-matrix.md`.

## Open follow-ups

- Future work is tracked in [backlog](backlog.md); renderer/overlay work is
  B-010, extension layers B-006, and terminal compatibility in
  `runbook/compatibility-matrix.md`.
- Main-screen resize/history reflow and synchronized-output fallback remain
  terminal-specific risks; keep the simple dock/history design unless evidence
  shows it is insufficient.
- The full `FramePlan`/commit-frontier/elastic-slots protocol remains deferred
  until evidence shows the simple dock/history design is insufficient.
- Keep the renderer scoped to dock/history/overlay contracts; do not grow it
  into a general TUI framework without evidence.

## Sources

- pi-tui: <https://github.com/earendil-works/pi/blob/main/packages/tui/README.md>
- pi write-up: <https://mariozechner.at/posts/2025-11-30-pi-coding-agent/>
- oh-my-pi renderer contract:
  <https://github.com/can1357/oh-my-pi/blob/main/docs/tui-core-renderer.md>
- oh-my-pi runtime internals:
  <https://github.com/can1357/oh-my-pi/blob/main/docs/tui-runtime-internals.md>
- Landscape survey:
  <https://nohzafk.github.io/posts/2026-09-28-how-coding-agents-draw-the-input-box>
- Signature Flicker: <https://steipete.me/posts/2025/signature-flicker>
