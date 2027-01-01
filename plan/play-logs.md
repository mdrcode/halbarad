# Play Logs

**Status:** implemented (2026-12-30); v1 writes strict `TranscriptLine` records
with optional annotations and no metadata header
**Last updated:** 2026-12-31
**Related:** `plan/backlog.md` B-132, `plan/architecture.md`,
`plan/archive/transcript.md`, `plan/annotations.md`, `plan/user-config.md`,
`plan/user-state.md`, `helpdocs/files-and-directories.md`,
`helpdocs/configuration.md`
**Crate:** `halbarad-play-logs`

## Goal

Materialize the live `Transcript` to user-owned files so players can review,
search, archive, and share play sessions. A play log is an on-disk
materialization of the committed transcript, not a screen recording and not a
diagnostic artifact.

The only v1 storage format is **MUD JSONL**: UTF-8 JSONLines where each record
serializes one committed `TranscriptLine` in a form a human can read and future
exporters can consume.

Play logging must never risk the stability or performance of the gameplay
experience. Serialization and file I/O happen on a dedicated worker thread; the
transcript binding path only hands a line to a bounded channel and never waits
for disk.

## Current state

- `[play_logs]` config exists in `UserConfig`:
  - `enabled` (default `true`)
  - `directory` (override; relative paths resolve against `config.toml`)
- `UserConfig::play_logs_dir(&HalbaradDirectories)` resolves the configured or
  platform Documents directory and returns `None` when disabled.
- `halbarad-transcript` owns the std-only leaf model:
  - `Transcript::bind_and_retain` assigns `LineId` and `Timestamp` together.
  - `Transcript::push`/`commit` validate unbound input before binding.
  - Retention evicts oldest lines without renumbering.
  - Resize replay reads retained lines and does not re-bind them.
- `Supervisor` owns the single live `Transcript`, constructs it with
  `UserConfig.lines_transcript_memory`, and borrows it to shell calls.
- The shell is the only transcript writer. Every logical line is typed with one
  of `LineKind::ServerOutput`, `ServerPromptEcho`, `UserInput`, `ScriptOutput`,
  `ClientNotice { level }`, or `ClientBanner`.
- Masked/secret input, live prompts, stream partials, dock state, and
  notifications are never committed to the transcript, so they cannot appear
  in a transcript-backed play log.
- `halbarad-config` provides private storage helpers (`0700` directories,
  `0600` newly created Unix files).
- `halbarad-play-logs` writes one flat-directory
  `halbarad-YYYYMMDD-HHMMSS.mud.jsonl` file per app run via a named worker
  thread and a bounded 10,000-line queue; startup, queue-overflow, and write
  failures warn once and never block transcript commits. `[play_logs] enabled`,
  `directory`, and `flush_interval_seconds` (default `5`) are implemented.
- Records include an optional `annotations` array when the committed
  `TranscriptLine` carries annotations; the field is omitted when empty.
- `halbarad render-log <template> [path]` renders MUD JSONL to `.txt` or `.html`;
  the in-shell `/render-transcript [html|txt]` renders retained transcript.
  Rendering strips ANSI/OSC and does not modify the source log.

## Design invariants

1. **Exactly once.** Every line bound to the live transcript emits exactly one
   play-log record, in `LineId` order. Batch commits emit in line order.
2. **Binding, not display.** Evicted lines were already emitted when bound;
   resize replay, renderer catch-up, and prompt redraws never duplicate lines.
   Rejected unbound batches emit nothing.
3. **Secrets stay out.** The logger only sees `TranscriptLine`s. Masked input is
   never transcribed, so it is not logged by construction. Do not add a second
   logging path from shell/input/connection.
4. **Gameplay never waits.** The binding callback only performs a non-blocking
   channel send (and a line clone) when logging is enabled. JSON serialization
   and disk I/O happen on the writer thread. Queue capacity is bounded at
   **10,000 lines**.
5. **Warn and continue always.** Startup open failure, queue overflow, and
   write errors never fail a transcript commit or terminate the session. They
   surface one warning per app run and play logging degrades or disables as
   needed; warnings do not flood. Disabled logging creates no directory, file,
   or thread.
6. **User data is private by default.** New log directories/files use private
   Unix permissions via existing config helpers; play logs are never pruned by
   diagnostics retention.
7. **The transcript crate stays a leaf.** Do not add `serde`, file I/O, or a
   dependency on `halbarad-play-logs` to `halbarad-transcript`.
8. **All transcript lines are materialized.** Client banners, notices, user
   input, prompt echoes, script output, and server output are all logged.
   **Known privacy caveat:** client notices/banners can include local paths or
   client-side errors; those become part of the log when shared. Keep the raw
   materialization in v1; future exporters can strip/redact local-only details.

## Architecture

```mermaid
flowchart LR
  Shell[Shell / Supervisor event loop] -->|Transcript::commit| T[Transcript]
  T -->|bind id + timestamp| O[PlayLogObserver]
  O -->|try_send line clone| Q[(bounded 10k-line channel)]
  Q --> W[Play log worker thread]
  W -->|serialize MUD JSONL| F[(play log file)]
  W -->|status / warning| S[Shared status]
  S -->|polled by supervisor| N[Notice, once per run]
```

### Transcript tap

The binding hook belongs at `Transcript` commit time. The supervisor creates a
`PlayLogObserver` (from `halbarad-play-logs`) and passes it into `Transcript`.
The observer lives behind a trait in the transcript crate:

```rust
pub trait TranscriptObserver: Send {
    fn line_bound(&mut self, line: &TranscriptLine);
}
```

`Transcript::new` stays observer-free. Add a constructor such as
`Transcript::with_observer(max_lines, observer)`. In `bind_and_retain`:

1. Assign `LineId` and `Timestamp`.
2. Call the observer once with the now-bound line, before retention eviction.
3. Store the line as today.

Consequences and decisions:

- The supervisor passes the `PlayLogObserver`; `Shell` trait methods and
  `Renderer` continue taking the concrete `Transcript`. No generic sink type
  propagates through shell, renderer, supervisor, examples, or test doubles.
- `Transcript` currently derives `Clone` and `Debug`. With an observer, both
  become non-trivial; drop `Clone` (no production caller clones transcripts)
  and implement `Debug` manually if needed. Never silently duplicate a log
  observer on clone.
- The observer cannot return an error. The play-log observer records failures
  in shared status and warns; transcript commit remains infallible.
- Observer cost when disabled is one `Option` check. When enabled, sending a
  line clones `TranscriptLine` (including `text`) across the thread boundary,
  then performs a fast `try_send`. JSON encoding and I/O stay off the shell
  thread. Avoid larger changes such as `Arc<str>` text until measurements
  justify them.
- Do not parameterize `Transcript<S>` generically: a defaulted generic would
  still force shell/renderer signatures to become generic over `S` or force
  type erasure at the supervisor boundary. Revisit generics only if a
  compile-time zero-cost sink is required later.

### Play logs service

Add `crates/halbarad-play-logs`:

- `PlayLogsOptions`: resolved directory and flush interval (from config; no
  format setting in v1).
- `PlayLogsService`: owns the worker thread, shutdown handle, and shared status.
- `PlayLogObserver`: implements `TranscriptObserver`; owns the channel sender
  and status handle.
- MUD JSONL serializer: maps `TranscriptLine`/`LineKind`/`NoticeLevel` to the
  wire schema; unit-tested independently from file I/O.

Worker design:

- Start from `[play_logs]` resolved in `main.rs` and passed through
  `SupervisorOptions` (same pattern as `UserStateOptions`). `Supervisor` starts
  the service and attaches the observer to its `Transcript`.
- Follow the existing diagnostics/user-state pattern: bounded queue, non-blocking
  `try_send`, named OS thread (`halbarad-play-logs`), shared warning/status.
  The worker owns the file and `BufWriter`; it serializes lines, batches writes,
  and flushes.
- Queue capacity is **10,000 lines** (internal constant; no new config key in
  v1). On full, drop the overflowing line without blocking, record the log as
  incomplete, surface one warning per app run, and continue accepting later
  lines when the queue drains. Do not emit a warning per dropped line.
- On unrecoverable write error or startup open failure, emit one warning and
  disable play logging for the run; gameplay continues. The supervisor polls
  `take_warning()` at event-loop checkpoints (next to history warnings) and
  commits a `Notice::warning` once.
- **Batching:** do not flush per record. Flush at most once per configured
  interval (default **5 seconds**), plus when the `BufWriter` fills and on
  shutdown. No per-record `fsync`.
- Shutdown happens after `ui.finish(&mut self.transcript)` so final flushed
  transcript lines are logged. Drain queued lines, flush, close, and join the
  worker with a small bounded wait (diagnostics-style timeout); if that needs
  more than a few lines, prefer a detached worker/process exit over a new
  coordination subsystem or main-loop plumbing.
- No Tokio task owns the writer; a named `std::thread` with a blocking receive
  loop keeps file I/O predictable and matches the requested model.

### MUD JSONL v1 schema

One UTF-8 JSON object per line; one trailing `\n` per record. Human-readable,
forward-flexible record shape:

```json
{"id":1,"ts":"2026-12-30T12:34:56.123Z","kind":"server_output","text":"Hello, world"}
{"id":2,"ts":"2026-12-30T12:34:56.250Z","kind":"user_input","text":"north"}
{"id":3,"ts":"2026-12-30T12:34:56.400Z","kind":"client_notice","level":"warning","text":"Connection lost"}
{"id":4,"ts":"2026-12-30T12:34:56.500Z","kind":"script_output","text":"\u001b[1;32mScript says hi\u001b[0m"}
```

Field mapping (from private `TranscriptLine` fields):

| JSON field | Source | Encoding |
|---|---|---|
| `id` | `TranscriptLine::id()` | integer `u64`; bound lines only |
| `ts` | `TranscriptLine::timestamp().unix_millis()` | RFC 3339 UTC string with millisecond precision (`2026-12-30T12:34:56.123Z`) |
| `text` | `TranscriptLine::text()` | exact string as stored, including SGR/OSC; JSON escapes control characters |
| `kind` | `TranscriptLine::kind()` | snake_case string |
| `level` | `LineKind::ClientNotice { level }` | `info` / `warning` / `error`; present only for `client_notice` |
| `annotations` | `TranscriptLine::annotations()` | optional array of `{ kind, text?, value?, render? }`; omitted when empty |

`kind` values:

```text
server_output
server_prompt_echo
user_input
script_output
client_notice   (plus "level")
client_banner
```

Design rationale:

- `ts` is an RFC 3339 UTC string instead of epoch milliseconds so a reader can
  immediately tell when the line occurred; millisecond precision preserves the
  full `Timestamp` value. Converting to Unix milliseconds is standard. `ts` is
  the shorter JSON field name for byte savings; the source `TranscriptLine`
  field remains `timestamp`.
- `kind` is a flat string with kind-specific optional fields (`level` for
  `client_notice`) rather than a nested enum object. This is easy for humans
  to read, `jq` to query, and future consumers to extend.
- **Flexibility:** readers should ignore unknown JSON fields; new semantic
  kinds can be added as new `kind` strings plus optional fields without
  changing the line envelope. Keep one flat object per line.
- **No header/version record in v1:** every line is a `TranscriptLine` record.
  If schema evolution needs explicit versioning later, add a version field or
  header when the first breaking change appears.
- Emit bound lines only. Committed lines always have both `id` and `timestamp`;
  unbound lines cannot reach the observer.
- Preserve raw rendered `text` for fidelity and future replay/rendering.
  Exporters will strip ANSI/OSC when rendering pretty output.
- Keep the serializer in `halbarad-play-logs`; do not derive serde on
  `halbarad-transcript` types. A future reader crate can share a DTO/schema
  module once a concrete reader exists.
- IDs are runtime-only monotonic transcript IDs. With one file per app run they
  start at `1` and preserve ordering; gaps are allowed if retention or future
  import behavior drops lines.

### File lifecycle and naming

Recorded v1 behavior:

- **One file per app run**, matching the transcript lifetime across startup,
  `/connect`, `/disconnect`, and `/reset`. Reconnects append to the same file.
  More logical file management is deferred to v2.
- **Directory:** resolved `UserConfig::play_logs_dir`; create it with
  `create_private_dir_all` when logging starts. Do not create anything when
  disabled.
- **Flat directory, simple naming:** no endpoint/profile/date directory
  hierarchy in v1. Filename: `halbarad-YYYYMMDD-HHMMSS.mud.jsonl` (UTC, e.g.
  `halbarad-20261230-123456.mud.jsonl`; collision suffix if needed); no
  endpoint/character slug. Use `create_new` so existing logs are never
  overwritten.
- **Open eagerly at startup** so path/permission errors surface immediately and
  the initial banner is captured. Writer-thread spawn failure removes the
  just-created file; otherwise an empty log may remain if the shell never opens.
  Errors are warning-only.
- **Permissions:** existing private storage helpers; existing user-chosen files
  are left untouched.
- **No rotation or pruning in v1.** Play logs are user-owned and persistent;
  diagnostics retention must never delete them. Rotation/session splitting is a
  future follow-up.

## Composition and ownership

```text
main.rs
  directories = HalbaradDirectories::from_env()
  play_log_options = user_config.play_logs_dir(&directories) -> PlayLogsOptions
  Supervisor::builder(...).with_play_logs(play_log_options)

SupervisorBuilder::build
  start PlayLogsService (or disabled)
  transcript = Transcript::with_observer(limit, play_log_observer)
  on start error: pending_notices.push(warning); transcript without observer

Supervisor::run_loop
  ... shell commits lines -> transcript -> observer -> channel ...
  ui.finish(&mut transcript)

Supervisor::run
  transcript.clear_observer()
  play_logs.shutdown()   // drain + flush + join, after finish
  user_state.shutdown().await
```

- `play_logs` remains startup-only user config; packages cannot override it.
- Configuration in v1: `[play_logs] enabled = true|false` (same enablement style
  as other nodes), the existing `directory` override, and
  `flush_interval_seconds = 5` (positive integer; default `5`). There is no
  `format` key; MUD JSONL is the only supported format. Packages cannot
  override these fields.
- Logging is disabled when `enabled = false` or directory resolution returns
  `None`; no worker, observer, or filesystem side effects.
- The supervisor remains the composition root and owns transcript logging
  lifecycle, alongside `UserStateService`. The shell stays unaware of play log
  files, channels, and formats.
- Future reader/exporter tooling will depend on `halbarad-play-logs` (or a
  shared format module), not on `halbarad-shell` or `halbarad-tui`.

## Backpressure, failure, and shutdown details

- **Queue:** 10,000-line bounded queue. Never block the shell on send.
- **Overflow:** drop the overflowing line, mark the log incomplete, warn once
  per app run, and keep the logger available for later lines when the queue
  drains. No warning flood.
- **Startup open failure:** warn once and continue with play logging disabled.
  Never fail app startup because play logs cannot be written.
- **Write error:** emit one warning, disable play logging for the run, and
  continue the MUD session. If the error is detected during shutdown, report
  via diagnostics/log; do not make the exit status a crash solely for a play
  log failure.
- **Flush:** flush at most once per `flush_interval_seconds` (default `5`
  seconds); also flush when the `BufWriter` fills and at shutdown. No
  per-record flush and no per-record `fsync`; a crash may leave up to one
  interval of buffered lines missing and/or a truncated final JSON record.
- **Shutdown wait:** bounded wait for a stuck disk write only if it stays a few
  lines; reuse the existing diagnostics timeout/ack style where it fits. Do not
  add a new shutdown framework or pollute `main.rs`.

## Recorded decisions

1. **File boundary:** one file per app run; v2 can add logical file management.
2. **Line scope:** log every committed `TranscriptLine`; secret input remains
   absent by construction. Local paths in client notices/banners are a known
   caveat for future exporters.
3. **Schema:** human-readable MUD JSONL schema above is implemented, including
   optional `annotations` records.
4. **Text fidelity:** exact `TranscriptLine.text`, including ANSI/OSC; exporter
   handles stripping/pretty rendering.
5. **Tap API:** optional `TranscriptObserver` in `halbarad-transcript`; the
   supervisor passes a `PlayLogObserver`.
6. **Failure policy:** never risk gameplay stability/performance; warn and
   continue always; 10k-line queue; overflow warns once per session, no flood.
7. **Flush/shutdown:** batch flush at most once per configured interval
   (`flush_interval_seconds`, default 5s), not per record; bounded shutdown
   wait only if small and contained.
8. **Naming:** flat play logs directory; simple name in v1; complex automatic
   naming/organization deferred.
9. **Format config:** MUD JSONL only in v1; no `format` key; `[play_logs]`
   enablement uses `enabled = true|false` like other nodes (existing `directory`
   override remains).
10. **Scope:** writer plus `.txt`/`.html` rendering via `halbarad render-log`
    and `/render-transcript`; interactive viewing/replay remains out of scope.
11. **Metadata:** skip header metadata in v1; every line is a strict
    `TranscriptLine` record (`id`, `ts`, `text`, `kind`, optional `level` and
    `annotations`).

## Schema decision: metadata/versioning

V1 skips header/session metadata to keep every line a strict `TranscriptLine`
record. JSON Lines has no native header mechanism; if session metadata (format
version, app version, endpoint, character, start time) is needed later, it can
be introduced as a first metadata record or a sidecar file alongside a future
format version.

## Test plan

- `halbarad-transcript`: observer receives each bound line once, in order,
  with assigned ID/timestamp; batch validation failure emits nothing; retention
  eviction still emits; resize/replay path does not emit; observer-free
  transcript unchanged.
- `halbarad-play-logs` serializer: exact JSON for every `LineKind` and
  `NoticeLevel`; quotes/newlines/control/Unicode/ANSI/OSC escaped correctly;
  unicode preserved as UTF-8; `ts` RFC 3339 timestamp fidelity; no unbound
  record; unknown fields are ignored by future readers by design.
- Worker/file tests: disabled mode creates no directory/file/thread; private
  permissions on Unix; flat filename collision handling; startup open failure
  warns once and disables; 10k queue overflow warns once and does not block;
  write failure disables and warns once; configured flush-interval batching;
  shutdown drains and flushes queued lines; truncated final line behavior
  documented.
- Supervisor integration/PTY: configure an isolated play log directory, start
  and quit, assert one file with expected line kinds/order; verify masked/secret
  input is absent; verify final `finish` lines are present; verify reconnect
  appends to the same file; verify warning notice appears once on failure.
- Performance smoke: ensure disabled path has no allocation/tap work; enabled
  bind path does not perform serialization or file I/O on the shell thread.

## Implementation slices (completed)

1. Added the optional `Transcript` observer hook and its tests; preserved
   existing shell/renderer APIs and confirmed no clone regressions.
2. Added the `halbarad-play-logs` crate with MUD JSONL DTO/serializer and
   schema/escaping tests.
3. Added the `PlayLogsService` worker, bounded 10k-line channel, flat file
   naming, permissions, warnings, batching, and graceful shutdown tests.
4. Wired config resolution through `main.rs`/`SupervisorOptions`, attached the
   observer, emitted startup/runtime warnings once, and added supervisor/PTY
   integration tests.
5. Updated `helpdocs/configuration.md`, `helpdocs/files-and-directories.md`,
   and changelog; removed "saving not yet available". Subsequent annotation
   support added optional `annotations` records.

## Out of scope for v1

- Interactive viewing/replaying MUD JSONL inside Halbarad.
- Rendered screenshots.
- Redaction/privacy filtering of local paths or sharing/upload integration.
- Compression or encryption.
- Automatic file naming/organization beyond a minimal timestamp filename.
- Log rotation, retention, pruning, or multi-process locking.
- Logging non-transcript UI/dock/stream/secret state.
