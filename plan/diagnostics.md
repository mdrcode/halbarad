# Diagnostics

**Status:** B-044 and B-047 implemented; logical protocol journal and headless
replay
**Last updated:** 2026-12-14
**Related:** `plan/backlog.md` B-044/B-045/B-047/B-055/B-056/B-057, `plan/archive/diagnostics-performance.md`, `plan/architecture.md`
**Crate:** `crates/halbarad-diagnostics`
**Environment:** `crates/halbarad-environment` (`HalbaradDirectories`, `HalbaradEnvironment`)
**User docs:** `helpdocs/files-and-directories.md`

## Goal

Provide a local diagnostic record of how Halbarad sessions and the application
have behaved. The first journal is `ProtocolLogicalJournal`: a decoded protocol
event stream. Exact raw wire journaling is deferred.

This crate is for diagnostics, not general user-data persistence. Completion
history, aliases, and preferences belong in separate stores.

## Scope

### Now: `ProtocolLogicalJournal`

- `halbarad-diagnostics` crate.
- `Diagnostics` service with a cheap cloneable handle.
- SQLite via SeaORM and migrations.
- One session per connection.
- Session metadata plus logical protocol events.
- Background worker; gameplay never waits on the database.
- SeaORM read access and headless replay CLI, including engine-state replay.

### Deferred: recorded TUI session playback

Read-only shell/renderer playback from recorded post-engine output, not by
re-running the current engine. Kept as backlog B-055 and depends on the
semantic/app event journal (B-056); the optional frame journal (B-057) provides
near-exact visual playback. TUI simulation playback is not a product path.
“95% accuracy” is a figurative/abstract goal, not a hard metric.

### Deferred: `ProtocolRawJournal`

Exact socket-boundary bytes for wire-accurate replay and low-level protocol
debugging. Kept as backlog B-045. It is a separate opt-in journal, not the
default storage foundation.

## Logical journal boundary

Emit at the connection/protocol boundary:

- inbound `TelnetEvent`s after MCCP/Telnet decoding
- outbound negotiation, subnegotiation, compression, echo, and charset events
- outbound application data from `send_line`, `send_bytes`, and `send_gmcp`
- session lifecycle
- origin (`server` or `client`), monotonic sequence, and timestamp

This preserves protocol semantics without promising exact compression bytes,
IAC escaping, fragmentation, or wire replay.

## Service

```rust
let diagnostics = Diagnostics::start(DiagnosticsConfig {
    database_url: "sqlite://halbarad-diagnostics.db".into(),
    journal: JournalConfig {
        logical: true,
    },
    retention: RetentionConfig::default(),
    ..Default::default()
})?;

connection.set_protocol_emitter(Some(Arc::new(
    diagnostics.logical_journal()
)));
```

- Disabled configuration returns a no-op handle.
- `ProtocolLogicalJournal` implements `ProtocolEmitter`.
- The app is the composition root: it creates `Diagnostics`, injects the
  journal into the connection, and owns shutdown. The shell has no diagnostics
  configuration or dependency.
- `emit` uses a queue and never blocks the shell.
- The worker batches inserts into transactions.
- `shutdown().await` drains the queue and closes open sessions.
- Database failure logs and disables journaling, not the MUD session.
- `Diagnostics::open` waits for readiness; `Diagnostics::start` does not.

## Diagnostics CLI

`halbarad diagnostics` reads the existing SQLite file with `mode=ro`. It does not
start the writer, apply migrations, prune sessions, or mutate the database.

```sh
halbarad diagnostics list
halbarad diagnostics list --limit 50 --json
halbarad diagnostics replay --latest
halbarad diagnostics replay <session-uuid> --format transcript
halbarad diagnostics replay --latest --format events --client
halbarad diagnostics replay --latest --format json
halbarad diagnostics simulate --latest --format state
halbarad diagnostics simulate --latest --format actions
halbarad diagnostics simulate --latest --format json
halbarad diagnostics replay --latest --ansi
```

- `list` shows recent sessions; `--json` emits a JSON array.
- `replay` reads logical events only; it does not run the engine.
  - `transcript` reconstructs lines and prompts with `ServerOutputBuffer`.
  - `events` emits one human-readable line per logical event.
  - `json` emits JSONL, one object per event.
- `simulate` runs the current `TelnetEngine` over recorded server events.
  - `state` prints a state snapshot per event and a final state.
  - `actions` prints `EngineAction`s per event.
  - `json` emits JSONL with actions and structured state.
  - It does not simulate user input, local commands, or ticks.
- `--client` includes client-origin events in replay; server events are the
  default.
- `--ansi` emits raw server application bytes and requires replay transcript.
- `--payload` adds payload hex to replay events/JSON output.
- `--timing`/`--speed` use recorded event timestamps.
- `--db` is a global session option accepting a path or SQLite URL; otherwise
  `HALBARAD_DIAGNOSTICS_DIR` and the platform diagnostics path are used.

The replay library exposes `SessionStore`, `SessionSummary`, and `ReplaySession`
from `halbarad-diagnostics`. `ReplaySource` projects stored events into
`ConnectionEvent`s for headless engine simulation.

See [Diagnostics CLI](../runbook/diagnostics-cli.md) for command examples and format
details.

## Schema

Implemented in `crates/halbarad-diagnostics/src/migration.rs`.

```text
sessions                              -- client connection lifetime; shared by all datasets
  id              INTEGER PRIMARY KEY    -- internal row id
  uuid            TEXT NOT NULL UNIQUE   -- UUIDv7 external identity
  started_at      INTEGER NOT NULL       -- unix microseconds
  ended_at        INTEGER
  end_reason      TEXT                   -- normal | error | NULL until startup reap
  end_detail      TEXT                   -- quit | disconnect | server_eof | shutdown | reaped | ...
  endpoint        TEXT NOT NULL
  client_version  TEXT NOT NULL
  journal         TEXT NOT NULL          -- JSON flags
  event_count     INTEGER NOT NULL DEFAULT 0
  payload_bytes   INTEGER NOT NULL DEFAULT 0

protocol_logical
  id              INTEGER PRIMARY KEY
  session_id      INTEGER NOT NULL REFERENCES sessions(id)
  seq             INTEGER NOT NULL       -- per session, monotonic
  origin          TEXT NOT NULL          -- 'server' | 'client'
  recorded_at     INTEGER NOT NULL       -- unix microseconds
  kind            TEXT NOT NULL
  payload         BLOB                   -- application bytes or JSON
  meta            TEXT                   -- optional JSON metadata
  preview         TEXT                   -- ANSI-stripped application text
  gmcp_module     TEXT                   -- full GMCP module token, NULL for non-GMCP
  payload_bytes   INTEGER NOT NULL DEFAULT 0
  UNIQUE(session_id, seq)
```

Initial `kind` values:

```text
application_data, telnet_send, negotiation, subnegotiation, compression,
echo, charset, gmcp_ready, gmcp_disabled, command, secret, error
```

`application_data` is encoded application bytes; `preview` is the decoded,
ANSI-stripped text. `origin` is `server` for inbound and `client` for outbound.
`telnet_send` is an encoded, uncompressed outbound Telnet frame. `secret` is a
redacted client-send marker. The `sessions` table is the sole lifecycle record;
there are no mirrored `session_start` / `session_end` events.

`meta` is per-kind JSON:

- `application_data`: `{ "ansi": bool, "encoding": "UTF-8" }`. The decoded,
  ANSI-stripped text lives in the separate `preview` column; `payload` remains
  exact.
- `telnet_send`: `{ "frames": [...] }` from structured outbound frames.
- `subnegotiation`: `{ "option": "...", "module": "...", "payload_text": "..." }`.
  `preview` is null.
- `negotiation`: `{ "command": "...", "option": "..." }`.
- `secret`: `{ "redacted": true, "bytes": N, "channel": "line" }`.

`telnet_send` frames are emitted structurally by `TelnetSession`; the worker
only serializes their metadata. The encoded bytes remain the payload.

`protocol_logical.payload_bytes` records the payload BLOB byte length;
`protocol_logical.gmcp_module` is populated only for GMCP subnegotiations and
contains the full module token (for example `Room.Chars.Set`). The writer
maintains `sessions.event_count` and `sessions.payload_bytes` for completed
sessions and periodically for active sessions. `sessions.end_detail` refines
`end_reason` with causes such as `quit`, `disconnect`, `server_eof`,
`shutdown`, or `reaped`.

## Configuration

- Central `DiagnosticsConfig`.
- Per-journal flags; disabled journals are no-ops.
- SQLite path/URL first, Postgres URL later.
- Protocol secret input is redacted by default; raw secret journaling requires
  explicit opt-in when `ProtocolRawJournal` lands.
- Env vars plus defaults for B-044; config file later.
- `HALBARAD_DIAGNOSTICS_DIR=<path>` overrides the diagnostics directory for
  both the database and log; `0` disables diagnostics storage.
- `HALBARAD_DIAGNOSTICS=0` disables diagnostics journaling.
- `HALBARAD_RETENTION_DAYS` and `HALBARAD_RETENTION_SESSIONS` override the
  default retention age and session count.
- Default database lives in the diagnostics directory:
  `$XDG_CACHE_HOME/halbarad` or `~/.cache/halbarad` on Unix, and
  `%LOCALAPPDATA%\halbarad\diagnostics` on Windows.

## Retention

Retention is fully configurable through `RetentionConfig`:

```rust
RetentionConfig {
    max_age: Duration,       // default 30 days
    max_sessions: usize,     // default 512
    prune_on_startup: bool,  // default true
}
```

- One SQLite database in the diagnostics directory.
- Prune only completed sessions; never prune the active session.
- Never delete individual events or split a session during pruning.
- Always keep the newest completed session.
- Keep the newest `max_sessions` completed sessions.
- Apply `max_age` to completed sessions, but never remove the newest.
- Delete sessions in one SQL statement; foreign-key cascade removes events.
- Retention does not use per-session byte accounting or event scans; the
  session/event counters are maintained for querying and debugging.
- Prune runs once, 30 seconds after startup in a background task; there is no
  periodic prune.
- Prune shares the writer connection; brief writer blocking is accepted.
- Prune orders by `started_at`; this is accepted for the single-connection client.

## Decisions

- **Default:** journal `ProtocolLogicalJournal` for real MUD connections; off for
  demo/in-memory.
- **Secrets:** elide protocol secret input by default.
- **Backpressure:** cap the queue at 100k events. On overflow, disable
  journaling for the diagnostics handle (all sessions on that handle) and log.
  Lifecycle `End` and `Shutdown` commands bypass the disabled flag; shutdown
  closes any still-open sessions with an error reason.
- **First slice:** storage, logical journaling, retention, and SeaORM reads.
- **Event shape:** one `protocol_logical` table; `protocol_raw` is a separate
  future table.
- **Session lifecycle:** `sessions` table only; no mirrored lifecycle events.
  Normal/error close sets `ended_at` and `end_reason`; a crash leaves
  `ended_at NULL`, and the next startup marks it error-ended.
- **Session IDs:** integer internal primary key plus a unique UUIDv7 `uuid`
  external identity.
- **Meta encoding:** per-kind JSON text in SQLite, JSONB-compatible for
  Postgres.
- **`telnet_send`:** store frame bytes plus structured outbound frame metadata
  emitted by `TelnetSession`; no worker-side re-parsing.
- **`application_data`:** store encoded application bytes; `preview` is a
  decoded, ANSI-stripped text column.
- **Preview parsing:** decode `application_data` with the negotiated encoding,
  then strip ANSI/control sequences with `vte` into `preview`; `payload`
  remains exact. Non-application events leave `preview` null.
- **Outbound GMCP:** stored as `subnegotiation` with `option = GMCP`.
- **Outbound send fidelity:** accepted/abandoned. The logical journal records
  outbound events at emission time, before the socket write completes; it is an
  attempted event, not a delivery guarantee. MCCP encoder failures may leave the
  session end reason normal. Revisit only if replay or delivery semantics require
  it.
- **Secrets:** `secret` event with null payload and redaction metadata.
- **Session granularity:** one session per connection. A session is exactly one
  client connection lifetime, from connect to close. It is not an app run or a
  user identity. Reconnecting creates a new session. If app-level grouping is
  needed later, add an `app_runs` table and link sessions to it.
- **SQLite:** one writer per process, WAL mode, `busy_timeout = 5s`.
- **Database failure:** log, disable journaling, keep the MUD session alive.
- **Worker isolation:** `Diagnostics::start` spawns a dedicated OS thread with
  its own current-thread runtime. Migrations, writer, and prune run there.
  `Diagnostics::open` waits for readiness; `Diagnostics::start` does not.
- **Maintenance:** startup reaps sessions left open by a previous process
  (`end_reason = error`, `end_detail = reaped`), then
  completed sessions are pruned 30 seconds after startup. `Diagnostics::flush`
  waits for queued writes; `is_ready` exposes worker readiness. `flush` and
  `shutdown` are bounded by a 20-second sanity timeout and log an error on
  timeout or worker failure. The reap assumes one diagnostics process per
  database.
- **Retention:** age plus session count; keep the newest completed session
  unconditionally; defaults are 30 days and 512 sessions.
- **Raw wire:** deferred as B-045.
- **Postgres:** use SeaORM throughout; only revisit if a needed query is not
  expressible in SeaORM.
- **Session creation:** create the session row only after a successful connect;
  failed connects leave no session.
- **Shutdown:** graceful shutdown drains the queue and closes any open sessions
  with an error reason; forced termination leaves the session open until the
  next startup reaps it.
- **Tests:** in-memory SQLite for migrations, ordering, redaction, and writer
  behavior; temp-file SQLite for file database and post-shutdown reads.
- **Config:** env vars plus `DiagnosticsConfig` defaults; config file later.
- **Diagnostics path:** `HALBARAD_DIAGNOSTICS_DIR` override; `0` disables
  diagnostics storage.
- **Database path:** diagnostics directory (`$XDG_CACHE_HOME/halbarad` or
  `~/.cache/halbarad` on Unix; `%LOCALAPPDATA%\halbarad\diagnostics` on
  Windows).
- **Tracing log:** diagnostics directory; `halbarad-diagnostics.log`.
- **Read API:** expose SeaORM's `DatabaseConnection` and entities; callers use
  SeaORM queries directly.
- **Replay:** headless logical replay (B-047); recorded TUI playback later
  (B-055) depends on the semantic journal (B-056); exact wire replay requires
  B-045.

## Phases

1. Crate, config, no-op service, SeaORM setup, migrations, in-memory SQLite tests. Done.
2. Logical journaling in the connection adapter plus session lifecycle. Done.
3. SeaORM read access. Done.
4. Headless logical replay (B-047) implemented.
5. Semantic/app event journal (B-056) and optional frame journal (B-057) deferred.
6. Recorded TUI playback (B-055) and `ProtocolRawJournal` / exact wire replay
   (B-045) remain deferred.
7. Postgres backend is unscoped future intent; no backlog item exists yet.

## Open questions

### API and replay

- Headless replay canonical comparison rules.
- Recorded TUI playback fidelity: semantic journal (B-056) versus optional
  frame journal (B-057), and which config/geometry context must be captured.
