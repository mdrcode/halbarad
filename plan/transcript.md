# Transcript Model and Crate

**Status:** proposal / design discussion; implementation not started
**Last updated:** 2026-12-22
**Related:** `plan/architecture.md`, `plan/backlog.md` B-011 and B-100,
`helpdocs/files-and-directories.md`, `crates/halbarad-renderer/src/transcript.rs`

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

There is not yet a semantic line type for committed history:

- `Transcript` is a bounded `VecDeque<String>` plus byte accounting
  (`crates/halbarad-renderer/src/transcript.rs`).
- `TranscriptSnapshot` is an owned `Vec<String>` clone.
- Renderer history input is `Vec<String>`, and wrapping/replay operates directly
  on strings.
- `ShellAction`, `EngineAction`, `ConnectionEvent`, and `Notice` are transient
  events/presentation effects, not persisted line entries.
- Typed transport wrappers such as `ServerLine` and `ServerPrompt` are flattened
  to text before history insertion:
  - server lines / stream completions → `ShellState::push_text`
  - notices → `Notice::styled_lines()` ANSI strings
  - banner, prompt echo, and local user input echo → `push_text`
  - script mutations (`gag`, `replace`, `append`, `style`) happen before display
    and leave only final rendered text
- `NoticeLevel` is converted to ANSI color and lost once written to history.
- `halbarad-script` has a private `StyledLine` parser for trigger mutation, but
  it is not a public transcript/line model.

As a result, a committed transcript line currently carries no source/kind
metadata—only rendered text with embedded SGR/OSC sequences. Prompt and input
state live elsewhere in shell/input modules, which is correct.

## Agreed direction

1. **Standardize on `TranscriptLine`.**
   Shell and renderer should produce/consume transcript lines rather than raw
   strings. Other components defer to the shared line type instead of defining
   parallel line schemas.

2. **Extract a leaf crate: `halbarad-transcript`.**
   It should depend only on `std` initially and own:
   - `TranscriptLine` / `LineKind`
   - `Transcript` and `TranscriptSnapshot`
   - `DEFAULT_TRANSCRIPT_MAX_LINES` / `DEFAULT_TRANSCRIPT_MAX_BYTES`

   `DEFAULT_RESIZE_REPLAY_LINES` and renderer wrap/replay mechanics stay in
   `halbarad-renderer`.

   Dependency direction:

   ```text
   halbarad-transcript        (leaf, std only)
      ↑                ↑
   halbarad-renderer   future agent/AI controller
      ↑
   halbarad-shell
      ↑
   halbarad-supervisor
   ```

   Rejected alternative: keep `Transcript` in `halbarad-renderer` and let future
   consumers depend on the renderer. That drags crossterm and terminal/input
   concerns into non-UI crates.

3. **`TranscriptLine` shape (initial draft).**
   Keep final rendered text for replay fidelity and add semantic origin:

   ```rust
   pub struct TranscriptLine {
       kind: LineKind,
       text: String, // final rendered text, including SGR/OSC
   }
   ```

   Candidate line kinds from the discussion:

   ```rust
   pub enum LineKind {
       ServerOutput,
       UserCommand,
       ScriptOutput,
       ClientNotice,
       ClientBanner,
   }
   ```

   `text` stays the final display text initially because resize replay requires
   exact ANSI/OSC content. AI/search consumers can later add ANSI-stripped views
   or structured metadata without changing replay; do not add AI-specific schema
   speculatively.

4. **Component responsibilities.**
   - `halbarad-transcript`: line kinds, line type, bounded transcript,
     snapshots, retention constants.
   - `halbarad-renderer`: terminal rendering, width wrapping, resize replay; consumes
     line text and stores lines in its live `Transcript`. Still owns the running
     transcript instance for now.
   - `halbarad-shell`: creates typed lines at commit points (server output,
     user echo, script output, notices, banner). `Shell::transcript_snapshot()`
     continues to expose an on-demand owned snapshot.
   - `halbarad-supervisor`: maps engine actions to shell presentation actions.
   - Future agent/AI crates depend on `halbarad-transcript`, not renderer/shell.

5. **Keep transcript behavior unchanged in the first cut.**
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
- The first extraction should be small and compiler-driven: move the transcript
  container to the new crate, introduce `TranscriptLine`/`LineKind`, and update
  shell/renderer/perf/docs. No terminal behavior changes.
- Prompt/input state remain owned by shell/input crates; the transcript crate
  only owns committed display history.
- Stream partials and the live dock are not transcript lines. Only completed
  committed lines enter `Transcript`.
- Secret input and secret prompts remain excluded from transcript history.

## Open questions / decisions needed

1. **Final `LineKind` variants.**
   Is `ScriptOutput` its own variant, or should script `echo()` map to
   `ClientNotice`? Is a separate `PromptEcho` kind useful, or should prompt echoes
   be `ServerOutput`? Should notice severity (`Info`/`Warning`/`Error`) be
   captured in metadata instead of only ANSI styling?

2. **Splitting script `echo` from server output.**
   Today `ScriptAction::Print` maps to `EngineAction::Print`, which is also used
   for server lines, and then to `ShellAction::Print`. That conflates script
   output with server output. To classify accurately we either add an
   engine/shell action variant (for example `ScriptOutput`) or define a
   deliberate coarse classification. This needs a decision before
   `LineKind::ScriptOutput` can be trusted.

3. **User command display vs raw command.**
   A `UserCommand` transcript line is the display echo, not necessarily the exact
   raw submission:
   - inline prompt echo may prefix the line with server prompt text;
   - local echo includes the configured input leader;
   - raw/expanded submission history already lives in `halbarad-user-state`.
   Decide whether future semantic consumers use transcript display text, user-state
   input history, or explicit metadata. Do not parse display text for raw
   commands.

4. **Prompt echo classification.**
   With `PromptEchoPolicy::Inline`, prompt + input may be one line (likely
   `UserCommand`); with `Separate`, prompt echo and local input are separate lines.
   Decide whether prompt echo is `ServerOutput` or needs its own kind.

5. **Script mutation provenance.**
   Gagged server lines are absent; replaced/styled/appended lines are stored as
   final rendered `ServerOutput` text, and original server text is lost. Confirm
   that final display text is sufficient for transcript consumers or decide
   whether original/unmutated text must be retained separately.

6. **Notice severity representation.**
   `NoticeLevel` currently becomes ANSI color in `Notice::styled_lines()` and is
   discarded. If warnings/errors matter semantically, capture severity in the
   line kind/metadata rather than styling alone.

7. **Transcript ownership.**
   Keep `PinnedRenderer` owning the live `Transcript` for now, or move ownership
   to shell/app state and pass lines into renderer for replay? Current proposal
   keeps renderer ownership to minimize change; shell snapshot remains the
   consumer API.

8. **Rich text vs raw ANSI text.**
   Should `TranscriptLine::text` remain raw final ANSI/OSC string (best for
   replay), or should the crate eventually model spans/cells? Start with raw
   string; structured styling or ANSI stripping can be added as views later.

9. **Snapshot API.**
   Keep an owned `TranscriptSnapshot` for on-demand consumers, or add borrowed
   iteration/streaming once an agent controller needs live updates. Do not
   overbuild the snapshot/stream API before B-011 requirements are concrete.

## Proposed first implementation slice

Without proposing AI behavior yet:

1. Create `crates/halbarad-transcript` with `LineKind`, `TranscriptLine`,
   `Transcript`, `TranscriptSnapshot`, and retention defaults.
2. Wire the crate into `halbarad-renderer`, `halbarad-shell`,
   `halbarad-supervisor`, root dev-dependencies, and the perf harness.
3. Replace renderer `Vec<String>` history input with `Vec<TranscriptLine>` and
   wrap/replay via `line.text()`.
4. Make shell commit helpers take/create typed lines at each source point:
   server output/stream/prompt echo, user echo, script output, notices, banner.
5. Update renderer/shell/perf tests and add assertions that line kinds survive
   insertion, retention, snapshots, and `/config` limit changes.
6. Update `plan/architecture.md` and perf docs with the new crate boundary and
   terminology.

Before step 4 can assign all kinds accurately, resolve open questions 1 and 2
(the `EngineAction`/`ShellAction` distinction for script output).
