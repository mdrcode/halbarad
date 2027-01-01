# User State

**Status:** input-history schema, store APIs, runtime wiring, supervisor-owned
persistence orchestration, layered live/restored in-memory history, background
single-connection service with ordered reads/writes, bounded queue, fail-open
warnings, async startup and history loading, managed-storage permission
hardening, and context-scoped recall implemented; repeat parsing, history
retention, and the deferred items below remain future work
**Last updated:** 2026-12-31
**Related:** `plan/backlog.md` B-048, B-086, B-103,
`helpdocs/files-and-directories.md`
**Crate:** `crates/halbarad-user-state`
**Environment:** `crates/halbarad-config` (`HalbaradDirectories`)

## Goal

Own durable user data that should survive sessions and backups: input history
(including effective expanded commands for future training), and later
profiles/preferences. Diagnostics are disposable and live in their own
directory.

This document records the input-history design and resolves the open questions
from the initial crate foundation.

## Storage boundary

Locations and overrides are documented in `helpdocs/files-and-directories.md`:

- Durable user state: app home (`HALBARAD_HOME_DIR` or platform home).
- Disposable diagnostics: diagnostics directory (`[diagnostics] directory` in
  `config.toml`, or platform default).
- Player logs: play logs directory (`[play_logs] directory` in `config.toml`,
  or operating system Documents folder plus `/halbarad/logs`; disabled by
  `[play_logs] enabled = false`, default `true`).

The user-state database is `halbarad.db` under the app home directory. The
database is managed by Halbarad, not hand-edited.

## Context

Every user-state item is keyed by `UserContext`:

- `endpoint`: server endpoint string as provided; preserved verbatim, with no
  trimming, scheme stripping, or case folding.
- `character`: trimmed character name, or `None` while blank/unknown.

`UserContext` is an enum with `Disconnected` and
`Endpoint { endpoint, character }` variants. The database uses
`character TEXT NOT NULL` with the empty string `""` as the endpoint-only
sentinel. In SQLite this avoids nullable uniqueness/query edge cases.
`Disconnected` maps to the reserved empty `(endpoint, character)` storage key
and never collides with an endpoint context. Contexts are constructed through
`UserContext`; only non-empty character names are retained.

### Context rules

- **Strict context recall:** retrieve history using whatever context is known.
  Use `(endpoint, character)` when character identity is known, otherwise use
  the endpoint-only context (`character = ""`).
- **Endpoint-only history is first-class:** on servers/clients without a
  profile identity signal, history continues to work under the endpoint-only
  context rather than being denied or dropped.
- **No fallback or mixing between scopes:** endpoint-only rows are not
  automatically included in character history, and character rows are not
  included in endpoint-only history.
- **No silent migration between contexts:** if character identity arrives
  after endpoint-only input, previously stored endpoint-only rows stay
  endpoint-only.
- **Character identity lifecycle:** per-MUD profile scripts own character
  identity through `context.set_character(name)` and
  `context.clear_character()`. The engine/telnet layer does not parse
  `Char.Name`; script actions become `EngineAction::SetCharacter(String)` and
  `EngineAction::ClearCharacter`. Names are trimmed and blank/multiline values
  are rejected. A non-empty name sets the active character; clearing keeps the
  endpoint context. Scripts must clear on logout, account/character-selection
  screens without disconnect, and server goodbye signals. Disconnect,
  connection loss, endpoint change, and script VM reset also clear the active
  character; fresh VM scripts may republish identity if they have authoritative
  state, otherwise it stays endpoint-only. The installed MUME profile uses
  `mume/scripts/context.luau` for this lifecycle.
- **Disconnected history:** no endpoint means `UserContext::Disconnected`. Input
  submitted while disconnected, including `/connect` and `/scripts`, is
  persisted and recalled under that empty scope. Connecting or disconnecting
  switches scopes without mixing disconnected rows with endpoint history.
  `/disconnect` submitted while connected belongs to the endpoint context at
  submission time. Initial disconnected startup loads the empty scope
  asynchronously; composing input remains responsive while it is pending.
- **Context switch:** whenever the active context changes, immediately clear
  both in-memory history layers and reset history navigation, leaving the
  composer's current draft text untouched. Enqueue an asynchronous load of the
  most recent persisted raw history for the new exact context before later
  submissions are queued; input handling remains responsive while it is
  pending. When the load completes for the still-active context, it populates
  the older restored layer below any live session submissions. Persisted
  history is not copied from the previous context, and a superseded pending
  load is dropped.
- Endpoint strings are preserved verbatim as stored by `UserContext`;
  character names are trimmed and case-preserved. No endpoint or character
  case folding in v1.

### Luau exposure

Current Luau exposure is intentionally narrow and one-way:

- `context.set_character(name)` validates/trims the name and emits
  `ScriptAction::SetCharacter` → `EngineAction::SetCharacter`.
- `context.clear_character()` emits `ScriptAction::ClearCharacter` →
  `EngineAction::ClearCharacter`.
- The supervisor remains the only owner of `ContextTracker`; script actions are
  applied in engine-action order, and existing history-sync machinery reloads
  the shell's history scope on change.
- The script host does not mirror `UserContext` (`endpoint`/`character`) or own
  user-state storage. Reload/VM-reset clearing happens in the supervisor, not in
  the Lua host.

Broader durable User Context / User State exposure to Luau is deferred until a
concrete consumer exists. Read-only context getters (`context.endpoint()`,
`context.character()`) would require pushing the supervisor's context snapshot
into the script host on connect/disconnect/context changes, and querying or
mutating durable user state would need an async/capability/privacy design
rather than exposing SQLite operations directly. Runtime ambient context
annotations (`context.annotate` / `context.clear_annotation`) are separate
transcript metadata owned by the script/shell/supervisor path; they do not
change `UserContext` scope or durable user state. Keep mutations action-based
so the supervisor stays the single context authority.

## Input submissions, fragments, and expansions

Input history has three distinct levels:

1. **Original submission** — exactly what the user submitted, used for recall;
   carries `repeat_count` for whole-submission multiplicity.
2. **Fragments** — the trimmed, non-empty shell compound segments; each carries
   `repeat_count` for per-fragment multiplicity.
3. **Expansions** — every effective outbound `SendInput` attributable to one
   fragment iteration, used for training and behavior analysis. Repeat counts
   supply multiplicity without duplicating rows.

Aliases are script callbacks, not textual macros:

- Direct input that reaches `TelnetEngine::apply_input` produces one
  `EngineAction::SubmitInput` equal to the fragment.
- A script alias can emit zero, one, or multiple `SendInput` actions, mapped to
  `EngineAction::SubmitInput`, and can perform local-only state changes.
- `send()` bypasses alias re-entry, so expansions are final outbound lines.
- Triggers, timers, and scripts can emit `SubmitInput` without a user
  submission. Those are **not** user-input expansions.

Secret input is never persisted. `ShellInput::Secret` bypasses history
and must produce neither a submission row nor fragment or expansion rows.

### Schema

Replace the current placeholder `input_history` columns (`entry` ->
`raw_input`), add `input_fragments`, and replace the placeholder expansion
columns in the initial migration. Before this slice, the runtime did not open
the database, so the initial migration was edited in place without a
compatibility migration. The runtime now opens the database at startup;
subsequent schema changes require new migrations.

```sql
PRAGMA foreign_keys = ON;

CREATE TABLE input_history (
  id               INTEGER PRIMARY KEY AUTOINCREMENT,
  endpoint         TEXT NOT NULL,
  character        TEXT NOT NULL DEFAULT '',
  raw_input        TEXT NOT NULL,
  recalled_history INTEGER NOT NULL DEFAULT 0 CHECK (recalled_history IN (0, 1)),
  repeat_count     INTEGER NOT NULL DEFAULT 1 CHECK (repeat_count >= 1),
  recorded_at      INTEGER NOT NULL -- Unix microseconds
);

CREATE INDEX idx_input_history_context
  ON input_history(endpoint, character, id DESC);

CREATE TABLE input_fragments (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  input_id     INTEGER NOT NULL REFERENCES input_history(id) ON DELETE CASCADE,
  ordinal      INTEGER NOT NULL,
  fragment     TEXT NOT NULL,
  repeat_count INTEGER NOT NULL DEFAULT 1 CHECK (repeat_count >= 1),
  UNIQUE(input_id, ordinal)
);

CREATE TABLE input_expansions (
  id             INTEGER PRIMARY KEY AUTOINCREMENT,
  fragment_id    INTEGER NOT NULL REFERENCES input_fragments(id) ON DELETE CASCADE,
  ordinal        INTEGER NOT NULL,
  expanded_input TEXT NOT NULL,
  UNIQUE(fragment_id, ordinal)
);
```

- `input_history.id` ordering is authoritative for history; `recorded_at` is
  metadata for retention/debugging.
- `recalled_history` is true when the submitted composer content came from
  history recall (even if edited before submission), and false when constructed
  without history recall. Importing persisted history into `InputHistory` does
  not create rows; the flag applies only when a recalled line is resubmitted.
  Exporters may use it to filter or weight recalled submissions.
- `input_history.repeat_count` is whole-submission multiplicity; default `1`.
- `input_fragments` stores trimmed, non-empty shell compound segments in
  `ordinal` order. `fragment` is the executable segment text; `raw_input`
  preserves exact source syntax.
- `input_fragments.repeat_count` is per-fragment multiplicity; default `1`.
  It repeats that fragment's complete expansion sequence.
- `input_expansions` attaches to a fragment and stores one iteration's
  outbound lines in `ordinal` order.
- Effective outbound order is:
  `(input_repeat_iteration, fragment.ordinal, fragment_repeat_iteration,
  expansion.ordinal)`. A whole-submission pass repeats the fragment sequence
  `input_history.repeat_count` times; within a pass, each fragment repeats its
  expansion sequence `input_fragments.repeat_count` times.
- Brace/group repeat syntax is not modeled yet; if adopted later, extend the
  schema rather than overloading these two repeat levels.
- `UNIQUE(input_id, ordinal)` and `UNIQUE(fragment_id, ordinal)` index their
  foreign-key columns for cascade deletes.

### Submission semantics

- One `input_history` row per raw user submission, matching what Up/Down recall
  shows.
- One `input_fragments` row per trimmed, non-empty compound segment, in order.
- One `input_expansions` row per effective outbound line produced by one
  fragment iteration, in order; zero rows is valid.
- Store raw input verbatim, including repeat modifiers, compound separators,
  and spacing. Skip empty/whitespace-only submissions.
- Compound input default delimiter is `;` (from shell config). For
  `n;shoot;flee;load crossbow`, where `shoot` aliases `shoot $target` and the
  target is `bear`:

```text
input_history.raw_input = "n;shoot;flee;load crossbow"
input_history.repeat_count = 1

input_fragments:
  ordinal 0, fragment "n",             repeat_count 1
  ordinal 1, fragment "shoot",         repeat_count 1
  ordinal 2, fragment "flee",          repeat_count 1
  ordinal 3, fragment "load crossbow", repeat_count 1

input_expansions:
  fragment "n",             ordinal 0, expanded_input "n"
  fragment "shoot",         ordinal 0, expanded_input "shoot bear"
  fragment "load crossbow", ordinal 0, expanded_input "load crossbow"
```

- If `flee` emits a normal client send, it gets an expansion row
  `expanded_input "flee"`; if it is a local-only alias, it remains a fragment
  with zero expansions.
- An alias emitting multiple sends produces multiple expansion rows under the
  same fragment, with consecutive `ordinal` values.
- A local-only alias (`t goblin`) produces a fragment with zero expansions.
- App/engine slash commands are stored in raw history and as fragments like
  other submitted lines (matching in-memory history), with expansions only for
  lines that actually flush to the server. `/quit`, `/connect`, `/disconnect`,
  and `/scripts` have no outbound expansion.
- Secret inputs are never stored. Future commands with secret-bearing
  arguments must be explicitly excluded or redacted before persistence.

### Repeat semantics

Repeat syntax/parser is not committed or implemented yet. The schema reserves
repeat modifiers at both existing levels so the choice can be made later
without a schema change:

- `input_history.repeat_count`: whole-submission multiplicity.
- `input_fragments.repeat_count`: per-fragment multiplicity.
- Both default to `1`. Effective outbound order repeats the whole submission
  sequence `input_history.repeat_count` times; inside each pass, each
  fragment's expansion sequence repeats `input_fragments.repeat_count` times.
- Multi-send aliases repeat as a unit at fragment level: if `shoot` expands to
  `shoot bear`, `look` and the fragment repeats 3 times, effective order is
  `(shoot bear, look)` three times.
- Powwow behavior observed for reference:
  - `n;#2 fart;n` repeats a single fragment: `n`, `fart`, `fart`, `n`.
  - `#2 {n; fart; n}` repeats a group: `n`, `fart`, `n`, `n`, `fart`, `n`.
  The first maps directly to `input_fragments.repeat_count`; the brace/group
  form is not modeled yet and remains deferred until we decide whether to
  support that syntax.
- Fragment text preserves the raw segment including repeat syntax; `raw_input`
  preserves the full source line. (If repeat parsing strips directives later,
  that is an implementation detail to settle with the syntax.)
- Do not implement repeat parsing yet. Validate counts (recommended
  `1..=1000`) when syntax is added.
- Delayed/timed repeat is out of scope. Expansion rows represent one iteration
  per fragment; repeat counts assume repeated iterations resolve to the same
  expansion sequence. Divergent outbound lines across repeated iterations
  (stateful aliases) remain an open question.

### Exclusions

These are not recorded in `input_history` / `input_fragments` /
`input_expansions`:

- Secret input.
- Trigger-, timer-, and script-generated outbound sends with no user
  submission.
- Expansion rows for queued outbound lines that were not actually flushed
  (for example a compound command aborted by `/quit` or `/connect` before
  flush);
  the parent submission and fragments still exist with those expansions absent.
- Empty/whitespace-only submissions.

User-started aliases that schedule a later timed `send()` are treated as
automation sends, not direct expansions of the raw input.

## History limits and write safeguards

- **No active history pruning, vacuuming, or rotation.** The store retains every
  submitted row; retention and database maintenance are deferred to B-086.
- **Recall load limit:** fetch up to the most recent 10,000 raw rows for the
  current context on a context switch. This is a read limit only; it does not
  delete stored history.
- **Maximum 128 expansion rows per submission.** Internal constant, not user
  configuration. This caps stored one-iteration rows; repeat counts can still
  multiply effective sends. If exceeded, persist the parent and fragments with
  no expansion rows and log a warning; do not silently truncate training
  targets.
- **Maximum 64 KiB per raw or expanded line.** Internal constant, not user
  configuration. Oversized submissions still execute normally but are not
  persisted; service logs a warning.
- Keep duplicates, including consecutive duplicates, in persisted rows. The
  in-memory `InputHistory` layers live session entries above restored
  persisted entries and collapses consecutive duplicates within each layer and
  at their boundary, so recall traverses unique consecutive entries only.
- Store and operations use transactions so parent, fragments, and expansions
  are atomic.

## Write path and failure policy

- **Capture timing:** capture the raw line with the submission; collect
  expansions from `EngineAction::SubmitInput` actions produced while handling
  that user submission. Only confirmed flushed lines become expansion rows.
- A submission that completes dispatch without outbound lines (local alias or
  accepted local command) records its parent with zero expansions.
- If dispatch/flush fails fatally, do not write a partial submission; the
  session is terminating and diagnostics covers the failure.
- **Single background service:** app sends record and history-load commands to
  one background task/channel owning one SQLite connection. The command queue is
  bounded (256 entries); enqueue uses nonblocking `try_send`, dropping overflowing
  records with a warning and failing overflowing history loads without blocking.
  SQLite uses WAL with `synchronous=NORMAL`: commits avoid per-submission
  fsync, clean shutdown checkpoints, and a power loss can roll back recent
  commits while keeping the database consistent. The UI/event loop never waits
  on the service or its commits.
  FIFO processing preserves write ordering, so a later history load observes
  earlier accepted submissions. History loads do not block input handling:
  supervisor `HistoryCoordinator` enqueues the load synchronously on a context
  switch, keeps at most one pending load future, and applies completed entries
  to the shell's older restored layer. Changing context replaces and drops the
  pending future; live submissions are a separate layer and are never merged
  with restored entries. Startup configuration resolution, database open, and
  migrations run on the background worker after the handle is returned, so the
  first shell render does not wait for the database; queued commands run once
  open succeeds.
- **Flush on shutdown:** stop accepting submissions and drain queued commands
  with a bounded 6s timeout (longer than SQLite's 5s busy timeout), then abort
  and await the worker if the timeout expires.
- **Fail-open:** user-state persistence must not make the client unusable.
  Startup/open failure logs a warning, disables persistence for the run, sets
  one user-facing warning notice, and exits the worker; queued and later
  commands fail without replacing that notice. Write failures are logged and
  skipped, not fatal; rate-limit repeated write warnings and surface one
  user-facing warning notice on the first failure. History load failures are
  logged, leave restored history empty for the target context (never showing
  another context's history), and surface one user-facing warning notice. The
  supervisor drains the warning slot before rendering and routes it to the
  shell as a warning notice.
- **No partial dirty state:** trigger/timer sends are never inserted as
  expansions; secret input never reaches the service.

## Multi-instance and permissions

- SQLite WAL, `busy_timeout = 5000`, and transactions provide best-effort
  multi-process safety; no exclusive app-instance lock is required for v1.
- Submission writes occur in transactions; SQLite serializes concurrent
  writers.
- Managed storage directories and newly created files use private Unix
  creation permissions (`0700` directories, `0600` files); existing paths are
  left untouched. Windows relies on user-profile ACLs. See
  `helpdocs/files-and-directories.md` for the storage sensitivity table.
- Secret input is never persisted. Backup and export policies remain open
  follow-ups.

## Training and privacy

- The database is local-only by default. No automatic upload or telemetry.
- Persistent history is used for local recall immediately.
- Training consumes expanded outbound lines (`input_expansions`) joined through
  `input_fragments` to `input_history`, with raw input and fragments as optional
  context; local-only fragments with zero expansions are excluded from action
  prediction. Exporters apply input and fragment `repeat_count`s when
  reconstructing effective order.
- Model training/export must be an explicit user-enabled path with a preview
  or clear export boundary; do not silently ship raw history to a model/service.
- `recalled_history` lets exporters exclude or down-weight recalled submissions
  when they would duplicate typed examples.
- Secret input is excluded by construction; secret-bearing slash commands and
  sensitive content redaction are revisited before any training export.
- `input_history.repeat_count` and `input_fragments.repeat_count` metadata let
  exporters expand multiplicity or preserve it; storage does not decide the
  training loss shape.
- The `input_fragments` layer keeps zero-expansion fragments (local aliases)
  distinct from expansion rows and makes raw→fragment→effective traceability
  explicit.

## App integration and API shape

Recommended store API additions/replacements:

```rust
pub struct SubmittedLineExpansion {
    pub expanded_input: String,
}

pub struct SubmittedLineFragment {
    pub fragment: String,
    pub repeat_count: u32,
    pub expansions: Vec<SubmittedLineExpansion>,
}

pub async fn record_submitted_line(
    &self,
    context: &UserContext,
    raw_input: &str,
    recalled_history: bool,
    repeat_count: u32,
    fragments: &[SubmittedLineFragment],
) -> Result<()>;

pub async fn recent_raw_history(
    &self,
    context: &UserContext,
    limit: usize,
) -> Result<Vec<HistoryEntry>>;

#[cfg(any(test, feature = "test-support"))]
pub async fn stored_submitted_lines(
    &self,
    context: &UserContext,
    limit: usize,
) -> Result<Vec<StoredSubmittedLine>>;
```

`stored_submitted_lines` is test-only support (enabled by the
`test-support` feature for integration tests), not part of the production
runtime path.

Runtime wiring opens the migrating user-state store in one background service
task that processes record and recall commands in order. The supervisor owns
`UserStateService`, `ContextTracker`, and `HistoryCoordinator`: it captures the
`UserContext` when a line is submitted, records lines through the service, starts
one history load per context transition, drains warnings into notices, and hands
completed history to the shell. Recording is fire-and-forget from the event
loop's perspective; a submission that cannot be queued (full queue or closed
service) logs a warning and sets the service warning slot without interrupting
the session. The shell has no user-state dependency; it exposes `clear_history`
and `restore_history` for the history layers.

Integration points:

- `ShellInput::Line` carries `halbarad_input::InputLine` with the original raw line,
  `recalled_history` flag, whole-line `repeat_count`, and post-split
  `InputLineFragment`s with per-fragment `repeat_count`.
- `recalled_history` is captured at submit time from shell history-recall state:
  true once the composer is populated from history recall, including if the
  recalled line is edited before submission; false for input composed without
  history recall. It resets after submission or when the composer is cleared
  without submitting.
- The submit path collects `SubmitInput` actions per fragment for one
  iteration, attributing each expansion to its fragment and preserving
  per-fragment order; input and fragment repetition stays in `repeat_count`
  rather than duplicating rows.
- Persistence happens after engine dispatch and outbound flush yields a stable
  result; queued-but-unflushed lines are not persisted.
- `InputHistory` has two single-writer layers: live session submissions and an
  older restored persisted snapshot. Navigation and reverse search index by age
  from newest, so restored entries filling in below never shift the active
  entry. Completion learns the combined oldest-to-newest view.
- On every context switch, including the initial `Disconnected` scope, the
  supervisor clears both shell history layers and synchronously enqueues an
  async query for newest-first raw history for the current exact context before
  later submissions are queued. When it completes for the still-current context,
  reverse to oldest-to-newest and set only the restored layer; live submissions,
  navigation, search, and composer draft are untouched. A context change before
  completion drops the pending future.
- Fetched raw history feeds existing Up/Down recall and completion behavior
  automatically; no separate persistent completion index in v1.

## Deferred / future questions

- Persisted Luau globals are deferred until they can be designed as an
  end-to-end Luau runtime feature (capture, restore, context scoping, types).
- Timed/delayed repeat syntax and an interval field if timing must be retained
  beyond raw syntax.
- Repeat parser syntax and semantics: Powwow-style `#N command` and `#N { ... }`
  brace groups/nesting, grammar, validation bounds, and whether to support
  groups at all. Schema currently reserves only input and fragment repeat
  counts.
- Whether divergent expansions across repeat iterations should materialize
  rows or remain compact multiplicity.
- Separate automation/outbound history for trigger/timer sends if needed for
  training or diagnostics (not part of user input).
- Persistent history search, ranking, and cross-context recall.
- Profiles/multiple identities beyond `(endpoint, character)`.
- Broader Luau exposure of durable User Context/User State: read-only context
  getters, capability-gated history queries, and context-scoped persistent
  script state. Durable context-key scope remains
  `context.set_character`/`clear_character` only; runtime ambient context
  annotations (`context.annotate`/`context.clear_annotation`) do not affect
  durable user state.
- Export/backup format and user-facing reset commands.
- History retention and database maintenance (B-086): context-size or age
  pruning, VACUUM/auto_vacuum, WAL/sidecar rotation, backups, and reset/export
  tooling. No active pruning is implemented.
- Aligning the initial SeaORM migration with the SQL sketch's `DEFAULT ''`
  sentinel and `CHECK` constraints; store APIs validate repeat counts and
  always write the sentinel.
- Redaction policy for sensitive slash-command arguments and arbitrary user
  text used in training.
- SQLite corruption recovery and backup policy.

## Acceptance/verification for implementation

- Store tests for context isolation, compound fragment splitting and
  expansion attribution/order, alias local-only and multi-send cases,
  `repeat_count` round-trip at input and fragment levels, duplicate retention,
  `recalled_history` round-trip, blank/oversize rejection, expansion-cap
  fallback, and reopen persistence.
- Unit tests for repeat parsing/validation once repeat syntax is chosen.
- App-level tests proving trigger/timer sends and secret input never create
  rows, endpoint-only context works without GMCP, compound short-circuits
  persist only flushed expansions, context switches clear both history layers
  and restore the persisted history below live entries for the new context, and
  read/write failures are non-fatal and surface warnings.
- Store/app tests for effective ordering once repeat syntax is implemented,
  covering whole-submission vs fragment repetition and multi-send aliases
  repeating as a unit.
- PTY check that persisted raw history is available on Up/Down after a
  reconnect/context switch for the same context, including endpoint-only
  servers.
- Explicit async-load test: while a context-switch history load is pending,
  Up does not recall another context's history and local input still works;
  once the load completes, loaded entries fill in below the preserved live
  entries in recall order.
