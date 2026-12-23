# Transcript Model and Crate

**Status:** first implementation slice landed; deferred reader APIs remain
**Last updated:** 2026-12-23
**Related:** `plan/architecture.md`, `plan/backlog.md` B-011 and B-100,
`helpdocs/files-and-directories.md`, `crates/halbarad-transcript/src/lib.rs`

## Goal

Treat the transcript as a first-class core primitive of a text-based game and
standardize all components on a shared `TranscriptLine` concept.

The motivating constraint is layering: a future agent controller and AI models
should be able to consume transcript types without depending on the terminal
renderer, crossterm, or shell UI. The transcript should be a small, reusable
value model, not an implementation detail of `PinnedRenderer`.

## Fundamental distinctions

These are separate concepts and must not be collapsed into one type:

- **Input** — composer state, editing, cursor, completion, recall, submission
  (`InputModel`, `InputState`, `InputLine`).
- **Prompt** — live server prompt tracking and echo policy (`LivePrompt`).
- **Transcript / TranscriptLine** — committed history of rendered logical lines,
  retained for resize replay and future consumers such as search or AI context.

A prompt may be echoed into transcript history, and user input is echoed as a
transcript line, but those are presentation events in history. The live prompt
and input/cursor state remain distinct primitives.

## Current state on main

The first transcript extraction slice is implemented:

- `halbarad-transcript` owns `TranscriptLine`, `LineKind`, `NoticeLevel`,
  `LineId`, `Timestamp`, bounded `Transcript`, `TranscriptCommit`, and
  `TranscriptSnapshot`, with typed binding, retention, commit-delta, and
  determinism tests.
- `Supervisor` owns the single live `Transcript`, constructs it from shell
  config limits, preserves it across lifecycle/config changes, and applies
  updated `transcript_lines` limits on `/config`.
- Shell synchronous operations that may commit or replay take `&mut Transcript`
  and converge on typed commit helpers: `commit_lines_with_notices` prepends
  queued notice lines; `commit_prepared_lines` handles empty checks, blank-line
  tracking, dock composition, and the single transcript-first order: commit to
  `Transcript`, receive the `TranscriptCommit` delta, then present it to the
  renderer. All `LineKind` variants are produced at their shell commit points.
- `PinnedRenderer` no longer owns a transcript or retention limits. Its
  `present` method consumes the committed `TranscriptCommit` delta with a
  borrowed `&Transcript`; live-only updates catch up retained lines after its
  projection cursor, and pending resizes replay retained history from the
  transcript. The shell does not branch on renderer replay state.
- `NoticeLevel` lives in `halbarad-transcript` and is re-exported by
  `halbarad-shell`; `Shell::transcript_snapshot()` is gone.
- The first `push_history_lines_raw` chain was replaced by
  `commit_prepared_lines` / `commit_lines_with_notices`; `commit_prepared_lines`
  now commits to `Transcript` first and presents the returned `TranscriptCommit`
  delta to the renderer, with focused tests for kinds, notice ordering/severity,
  banner splitting, timestamp flush bounds, retention-zero delta rendering,
  catch-up, replay metadata stability, and config-driven transcript limits.
- `halbarad-script`'s private `StyledLine` parser remains separate from the
  public transcript/line model; prompt and input state remain owned by
  shell/input modules.

## Agreed direction

1. **Standardize on `TranscriptLine`.**
   The shell produces and commits typed transcript lines; the renderer consumes
   them for display and resize replay; the supervisor owns the live transcript.
   Other components defer to the shared line type instead of defining parallel
   line schemas.

2. **Extract a leaf crate: `halbarad-transcript`.**
   It should depend only on `std` initially and own:
   - `TranscriptLine` / `LineKind` / `LineId` / `NoticeLevel` / `Timestamp`
   - `Transcript` and `TranscriptSnapshot`
   - `DEFAULT_TRANSCRIPT_MAX_LINES` / `DEFAULT_TRANSCRIPT_MAX_BYTES`

   `DEFAULT_RESIZE_REPLAY_LINES` and renderer wrap/replay mechanics stay in
   `halbarad-renderer`.

   Dependency direction:

   - `halbarad-transcript` is the std-only leaf.
   - `halbarad-renderer`, `halbarad-shell`, and `halbarad-supervisor` depend on
     it.
   - `halbarad-shell` depends on `halbarad-renderer` and receives transcript
     borrows from the supervisor.
   - `halbarad-supervisor` depends on `halbarad-shell`, owns the live
     `Transcript`, and calls shell with transcript access.
   - Future agent/AI crates depend on `halbarad-transcript` types and query the
     supervisor for transcript access.

   Rejected alternative: keep `Transcript` in `halbarad-renderer` and let future
   consumers depend on the renderer. That drags crossterm and terminal/input
   concerns into non-UI crates. Also rejected: renderer/shell ownership of the
   live transcript, which would force future agent/search access to route
   through UI state instead of the supervisor.

3. **`TranscriptLine` shape.**
   Keep final rendered text for replay fidelity, semantic origin, and transcript
   binding:

   ```rust
   pub struct LineId(u64);
   pub struct Timestamp(u64); // milliseconds since Unix epoch

   pub struct TranscriptLine {
       id: Option<LineId>,           // None = unbound; Some = committed
       timestamp: Option<Timestamp>, // None = unbound; Some = commit time
       text: String,                 // final rendered text, including SGR/OSC
       kind: LineKind,
   }

   pub enum LineKind {
       ServerOutput,
       ServerPromptEcho,
       UserInput,
       ScriptOutput,
       ClientNotice { level: NoticeLevel },
       ClientBanner,
   }
   ```

   `TranscriptLine` fields are private. Callers create unbound lines with
   `id: None` and `timestamp: None`; `Transcript` assigns the ID and timestamp
   together and stores the bound line. There is no separate draft, envelope, or
   per-variant payload struct type.

   `Timestamp` is a lightweight wall-clock commit timestamp: a `u64` count of
   milliseconds since the Unix epoch, sampled when the line is bound to the
   transcript. It records binding/commit time, not origination time: a queued
   notice is stamped when flushed, and a script-output line when its logical
   line completes or is flushed. Unbound lines have `timestamp: None`; committed
   lines and snapshot lines always have `Some`. `LineId` remains the
   authoritative ordering; wall-clock time can adjust or tie within one
   millisecond.

   `text` stays the final display text initially because resize replay requires
   exact ANSI/OSC content. AI/search consumers can later add ANSI-stripped views
   or structured metadata without changing replay; do not add AI-specific schema
   speculatively.

   Notice severity is carried inline in `LineKind::ClientNotice { level }` using
   `NoticeLevel` (`Info`/`Warning`/`Error`) owned by the leaf transcript crate.
   The stored text still includes ANSI styling. `NoticeLevel` moves from
   `halbarad-shell` into `halbarad-transcript` and is re-exported by the shell.

   Commit-point mapping:

   | Commit source | Kind |
   |---|---|
   | Server line after script mutation | `ServerOutput` |
   | `ShellAction::EngineOutput` (`Core.Goodbye` reason) | `ServerOutput` |
   | Standalone prompt echo: `PromptEchoPolicy::Separate`, empty submit, or secret prompt echo | `ServerPromptEcho` |
   | Local input echo (`leader + input`) | `UserInput` |
   | Inline prompt + input combined line | `UserInput` |
   | Complete Lua `print()` lines | `ScriptOutput` |
   | Shell notice lines | `ClientNotice { level }` |
   | Startup / reset banner lines | `ClientBanner` |

   Live prompts, input/cursor state, dock status, desktop notifications, and
   unfinished script-output partials never become transcript lines.

4. **Line IDs, timestamps, and binding.**
   - `LineId` is a newtype around a monotonically increasing `u64`, assigned by
     `Transcript` at insertion starting from `1`. IDs are never reused.
   - `id: None` and `timestamp: None` mean the line is not bound to a transcript
     yet; binding sets both. `Transcript::push`/`extend` bind unbound lines;
     pushing an already-bound line is rejected rather than reusing or
     overwriting its ID/timestamp. `extend` validates the whole input batch
     before mutating so rejection cannot partially bind a batch.
   - `Timestamp` is `u64` milliseconds since the Unix epoch, assigned together
     with `LineId` when the line is bound. `Transcript::push`/`extend` stamp with
     `Timestamp::now()`. Public `push_at`/`extend_at` variants accept an explicit
     `Timestamp` for deterministic tests and future explicit-time imports; no
     clock trait, generic, or clock plumbing is threaded through shell or
     supervisor interfaces.
   - One timestamp is sampled per `push`/`extend` (or `push_at`/`extend_at`)
     call, so all lines bound in one batch share it; `LineId` preserves exact
     ordering within the batch and across wall-clock ties or adjustments.
   - Every committed logical line consumes an ID, including empty lines and
     lines later dropped by retention limits (for example `max_lines == 0` or
     larger than the byte budget). Retained lines therefore may have ID gaps.
   - IDs and timestamps are assigned at final insertion, after line splitting
     and notice flushing, so they follow transcript display order. Queued
     notices are stamped at flush time, not when enqueued; script output is
     stamped when complete lines are drained or the partial is flushed.
   - `set_limits` evicts without renumbering or re-stamping; resize replay
     reuses stored IDs and timestamps and never mints new ones.
   - IDs and timestamps survive `/connect`, `/disconnect`, `/reset`, and
     `/config` with the transcript. They are runtime-only and reset when the
     app starts a fresh transcript; they are not durable identifiers.
   - `id()` returns `Option<LineId>` and `timestamp()` returns
     `Option<Timestamp>` to expose binding state; lines returned by snapshots
     always carry `Some` for both.

5. **Ownership, write path, and AI access.**
   - `Supervisor` owns the single live `Transcript` instance alongside its
     engine, connection, context, and user state. It constructs the transcript
     from shell config limits and preserves it across `/connect`, `/disconnect`,
     `/reset`, and `/config`.
   - Shell is the single presentation commit scheduler. It receives a temporary
     `&mut Transcript` during shell calls (open, actions, input, reset, render,
     finish), creates unbound `TranscriptLine`s, applies prompt/notice/output/
     banner ordering rules, commits through `Transcript::commit`, and then
     presents the returned `TranscriptCommit` delta to the renderer.
   - Renderer never owns the transcript. It receives the committed delta plus a
     transcript borrow for catch-up/resize replay; it owns terminal layout, live
     dock, wrapping, projection cursor, and the resize replay window only.
   - Connection, engine, and scripts never receive transcript access or write
     lines directly. They emit protocol events/actions; only shell mutates
     transcript state through the supervisor's event-loop borrow.
   - Future AI/agent queries live behind supervisor, not shell. Reads/searches
     use supervisor-owned query methods returning snapshots or ranges keyed by
     `LineId`; commands route through supervisor's normal engine/input path. Do
     not expose `Shell::transcript_snapshot()` as the AI interface, and do not
     add `Arc<Mutex<Transcript>>` while single-owner event-loop borrowing
     suffices.
   - Shell trait methods that commit lines or need replay receive transcript
     access; `Shell::transcript_snapshot()` is removed. Renderer transcript
     ownership, `transcript()` accessors, and retention-limit setters move to
     supervisor/transcript; renderer keeps only replay-window configuration.

6. **Natural commit paths by variant.**
   - `ServerOutput`: connection line → engine/script mutation →
     `EngineAction::ServerLine` → shell prompt-generation check → commit.
     `Core.Goodbye` (`EngineOutput`) maps to `ServerOutput`.
   - `ServerPromptEcho`: shell `PromptTracker` + echo policy on `Separate`, empty
     submit, or secret prompt echo; inline prompt+input is `UserInput`.
   - `UserInput`: shell submit path (`echo_plan`, leader expansion, display echo
     only); empty and secret submits do not commit `UserInput`.
   - `ScriptOutput`: Lua `print` → `ScriptAction::Print` →
     `EngineAction::ScriptOutput` → shell `OutputLineBuffer`; only complete
     logical lines commit, while the partial stays live and flushes on
     reset/finish.
   - `ClientNotice`: engine/supervisor origin → `ShellAction::Notice` → shell
     notice queue → flush/styling with `NoticeLevel`; notices flush before the
     next history batch and during render.
   - `ClientBanner`: shell expands the configured banner template on open/reset,
     after pending-output flush; `script_banner` is embedded in a lifecycle
     `ClientNotice`, not `ClientBanner`.

7. **Component responsibilities.**
   - `halbarad-transcript`: line kinds, notice level, line IDs/timestamps/binding,
     line type, bounded transcript, snapshots, retention constants.
   - `halbarad-renderer`: terminal rendering, width wrapping, live dock, resize
     replay; consumes transcript lines/text and owns no transcript instance or
     retention limits.
   - `halbarad-shell`: input/composer/prompt/notice/output scheduling, terminal
     presentation, shell config; creates typed unbound lines and commits them
     via borrowed transcript; no transcript ownership or query API.
   - `halbarad-supervisor`: owns `Transcript` and app lifecycle; maps
     engine/script actions to shell presentation actions; routes transcript
     queries/commands for future AI; passes transcript borrows through the event
     loop.
   - Future agent/AI crates depend on `halbarad-transcript` for types and query
     supervisor for transcript access, not renderer/shell.

8. **Keep transcript behavior unchanged in the first cut.**
   Retention limits (10,000 logical lines, 8 MiB content bytes), replay window
   (5,000 logical lines), wrapping, deferred resize, `/config` behavior, and
   snapshot-on-demand semantics should remain unchanged.

## Discussion summary

- The transcript is arguably the core concept of a text-based game, alongside
  prompt and user cursor/input. Treating it as renderer internals undersells
  where agent/AI features will read it.
- However, standardization is not just moving a file: the current transcript
  erases line origin before insertion. That is the main gap to close with
  `TranscriptLine`.
- We explicitly separated the three primitives after review: Input, Prompt, and
  Transcript/TranscriptLine are distinct and should not be modeled as variants
  of one another.
- The implementation should stay compiler-driven and behavior-preserving, but it
  now includes moving live transcript ownership to the supervisor and making the
  renderer replay-only: extract the crate, introduce typed lines, pass transcript
  borrows through shell calls, and update shell/renderer/perf/docs. No terminal
  behavior changes.
- Prompt/input state remain owned by shell/input crates; the transcript crate
  only owns committed display history. The supervisor owns the live transcript
  instance; shell schedules commits and renderer replays borrowed history.
- Stream partials and the live dock are not transcript lines. Only completed
  committed lines enter `Transcript`.
- Secret input is excluded from transcript history. Prompt text echoed around a
  secret submission follows `PromptEchoPolicy` and is not treated as secret.
- Ownership is supervisor-owned: shell schedules and commits display lines,
  renderer replays, and connection/engine/scripts only emit events/actions.
  Future AI/query access routes through supervisor, not shell.
- Timestamps are wall-clock commit metadata assigned with `LineId` when lines
  bind to `Transcript`; unbound lines have none, and snapshots/replay preserve
  stored values. `LineId` remains the ordering authority.

## Resolved decisions

- **Commit mapping.** Use the mapping table above. The `EngineOutput` action
  currently carries only the server's `Core.Goodbye` reason and maps to
  `ServerOutput`.
- **Line representation and IDs.** Use one `TranscriptLine` type with
  `id: Option<LineId>`, `timestamp: Option<Timestamp>`, `text`, and `kind`.
  Unbound lines start with both metadata fields `None`; `Transcript` binds
  committed lines with monotonic IDs and timestamps. There is no separate
  draft/envelope/body type family. Snapshot consumers receive bound lines with
  `Some(id)` and `Some(timestamp)`.
- **Batch binding atomicity.** `Transcript::commit` pre-validates all lines,
  rejects an already-bound line before binding any line in the batch, and
  returns a `TranscriptCommit` delta containing all bound lines even when
  retention immediately evicts them.
- **Timestamps.** Use a lightweight `u64` wall-clock millisecond timestamp since
  the Unix epoch, assigned when the line is bound, not at origination. One
  timestamp is sampled per `Transcript::push`/`commit` call (batch lines share
  it); `LineId` remains authoritative order. Timestamps are runtime-only,
  preserved by snapshots/replay/lifecycle changes, and omitted on unbound lines.
  Queued notices and partial script output are stamped at flush/binding time,
  not when queued or partially received.
- **Timestamp seam.** Production calls use `Transcript::push`/`commit`, which
  stamp with `Timestamp::now()` internally. Public `push_at`/`commit_at` methods
  accept an explicit `Timestamp` for deterministic tests and future explicit-
  time imports. Do not add a clock trait, generic clock parameter, or clock
  plumbing through shell/supervisor APIs.
- **User input display vs raw command.** A `UserInput` transcript line is the
  display echo only:
  - inline prompt echo may prefix the line with server prompt text;
  - local echo includes the configured input leader;
  - raw/expanded submission history lives in `halbarad-user-state`.
  Do not parse transcript display text for raw commands or add raw-command
  metadata in the first cut.
- **Inline prompt echo.** With `PromptEchoPolicy::Inline`, the combined prompt
  and input line is `UserInput`. Standalone prompt echoes are
  `ServerPromptEcho`.
- **Script mutation provenance.** Gagged server lines are absent; replaced,
  styled, and appended lines are stored as final rendered `ServerOutput` text.
  Original unmutated server data remains a diagnostics/protocol-layer concern,
  not transcript data.
- **Notice severity.** Capture `NoticeLevel` as metadata on `ClientNotice`
  lines instead of discarding it to ANSI styling alone.
- **Transcript ownership and write path.** `Supervisor` owns the live
  `Transcript`. Shell borrows it to schedule and commit presentation lines;
  renderer borrows it for catch-up and resize replay; connection, engine, and
  scripts never mutate it. Future AI/query access routes through supervisor.
  `Shell::transcript_snapshot()` is removed in favor of supervisor-side
  query/snapshot access.
- **Rich text vs raw ANSI text.** `TranscriptLine::text` remains the final raw
  ANSI/OSC string. Do not model spans or cells initially; structured styling or
  ANSI-stripped plain-text views can be added later.
- **Snapshot API.** Keep an owned `TranscriptSnapshot` of `TranscriptLine`s for
  on-demand consumers, exposed through supervisor access rather than the shell
  trait. Do not add borrowed iteration or streaming until B-011 requirements are
  concrete.
- **Renderer/shell transcript borrow interface.** Supervisor owns `Transcript`;
  `Shell` takes `&mut Transcript` for synchronous operations that may commit or
  replay (`open`, `apply_action`, `reset_session`, `render`, `handle_input`,
  `finish`) and no transcript for `apply_config`, `next_input`, and read-only
  helpers. Shell commits lines first and calls `PinnedRenderer::present` with
  the returned `TranscriptCommit` delta and borrowed `&Transcript`; live-only
  updates (`set_live_with_cursor`, `clear_live`) also borrow `&Transcript` to
  catch up retained lines or resolve a pending resize. The renderer tracks its
  projection cursor and owns replay/wrapping policy without exposing replay
  state to the shell.

## Open questions

- **Supervisor query surface (deferred to B-011).** Decide final AI/search read
  APIs: owned snapshots vs ranged queries vs search/filter helpers, and whether
  async background consumers query by message and receive snapshots or borrow
  during event-loop turns. Do not build this in the first slice.
- **UserInput-to-raw-submission correlation (deferred to B-011).** Decide
  whether future AI/search needs an explicit link from a `UserInput` transcript
  line to its `SubmittedLine` record in `halbarad-user-state` (shared ID, lookup,
  or none). Keep display echo and raw state separate until concrete needs exist.

## First implementation slice (landed)

Without proposing AI behavior yet:

1. Create `crates/halbarad-transcript` with `LineId`, `Timestamp`, `LineKind`,
   `NoticeLevel`, `TranscriptLine`, `Transcript`, `TranscriptCommit`,
   `TranscriptSnapshot`, and retention defaults; implement binding/rejection
   (atomic `commit`), ID monotonicity, timestamp assignment sharing per batch
   via `push_at`/`commit_at` (with `push`/`commit` using `Timestamp::now()`),
   retention, commit-delta, and snapshot semantics with deterministic unit
   tests. **Landed.**
2. Wire the crate into `halbarad-renderer`, `halbarad-shell`,
   `halbarad-supervisor`, root dev-dependencies, and the perf harness. Move
   `NoticeLevel` from shell into the transcript crate and re-export it from
   shell.
3. Move live `Transcript` ownership from `PinnedRenderer` to `Supervisor`:
   construct it from shell config limits, preserve it across lifecycle/config
   changes, update limits on `/config`, and expose supervisor-side
   snapshot/query plumbing for tests and future consumers.
4. Change the `Shell` trait and supervisor event loop to pass `&mut Transcript`
   (or `&Transcript` where read-only) for open, actions, input, reset, render,
   and finish; remove `Shell::transcript_snapshot`; update fake shells and
   supervisor tests.
5. Simplify `PinnedRenderer`: remove internal `Transcript`, transcript
   accessors, and retention-limit ownership; keep only the resize replay window;
   present committed deltas from `TranscriptCommit`, catch up retained lines,
   and replay borrowed transcript history without minting new IDs.
6. Replace shell string commit paths with typed unbound `TranscriptLine`
   commits for all variants; preserve prompt suppression/echo policy, notice
   queue/severity/flush ordering, script-output buffering and partial flush,
   banner expansion, and inline prompt+input classification.
7. Update renderer/shell/perf tests and add coverage for monotonic IDs,
   binding/rejection, timestamp assignment (unbound `None`, batch sharing,
   snapshots/replay/lifecycle preservation, flush-time stamping for notices and
   script output), retention gaps, replay stability, line-kind commit paths,
   notice severity, shell/supervisor ownership, and `/config` limit changes.
8. Update `plan/architecture.md`, perf docs, and related backlog/help docs with
   the transcript crate, supervisor ownership, shell commit-scheduling boundary,
   renderer replay-only role, and timestamp semantics. Keep `B-011` deferred; do
   not implement an AI query API speculatively.

The `EngineAction`/`ShellAction` script-output distinction is already in place
(`ScriptOutput` vs `EngineOutput`; `EngineOutput` maps to `ServerOutput` for its
current `Core.Goodbye` producer).
