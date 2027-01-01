# Diagnostics

**Status:** B-044 and B-047 implemented; logical protocol journal, exhaustive
observation vocabulary, and read-only diagnostics CLI (`list`/`show`)
**Last updated:** 2026-12-31
**Related:** `plan/backlog.md` B-044/B-045/B-047/B-055/B-056/B-057, `plan/archive/diagnostics-performance.md`, `plan/architecture.md`
**Crate:** `crates/halbarad-diagnostics`
**Environment:** `crates/halbarad-config` (`HalbaradDirectories`)
**User docs:** `helpdocs/files-and-directories.md`

## Goal

Provide a local diagnostic record of how Halbarad sessions and the application
have behaved. The first journal is `ProtocolLogicalJournal`: a decoded protocol
event stream. Exact raw wire journaling is abandoned (B-045).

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
- SeaORM read access and read-only diagnostics CLI (`list`/`show`).

### Abandoned: recorded TUI session playback

Read-only shell/renderer playback from recorded post-engine output, not by
re-running the current engine. Abandoned in the backlog along with the
semantic/app event journal (B-056) and optional frame journal (B-057): no known
TUI bug or regression-fixture need justified historical playback. TUI
simulation playback is not a product path. “95% accuracy” is a
figurative/abstract goal, not a hard metric.

### Abandoned: `ProtocolRawJournal`

Exact socket-boundary bytes for wire-accurate replay and low-level protocol
debugging. Abandoned as B-045: the logical protocol journal covers current
diagnostics needs, and no known bug or exact wire-replay need justifies an
opt-in raw-bytes journal.

## Logical journal boundary

Emit at the connection/protocol boundary:

- inbound server protocol events decoded from `TelnetEvent`s
- outbound session-generated Telnet frames emitted individually as
  `Negotiation`, `Command`, or `Subnegotiation` with `origin = client`
- outbound application data and GMCP subnegotiations from `send_line`,
  `send_bytes`, and `send_gmcp`
- session lifecycle
- origin (`server` or `client`), monotonic sequence, and timestamp

Observations are logical actions, not encoded wire batches. The logical journal
preserves protocol semantics without promising exact compression bytes, IAC
escaping, fragmentation, or wire replay; exact raw wire bytes are abandoned
(B-045).

## Service

```rust
let diagnostics = Diagnostics::start(DiagnosticsConfig {
    database_url: "sqlite://halbarad-diagnostics.db".into(),
    journal: JournalConfig {
        logical: true,
    },
    ..Default::default()
})?;

connection.set_protocol_journal(Some(Arc::new(
    diagnostics.logical_journal()
)));
```

- Disabled configuration returns a no-op handle.
- `ProtocolLogicalJournal` implements `ProtocolJournal`.
- The app is the composition root: it creates `Diagnostics`, injects the
  journal into the connection, and owns shutdown. The shell has no diagnostics
  configuration or dependency.
- `record` uses a queue and never blocks the shell.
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
halbarad diagnostics show --latest
halbarad diagnostics show <session-uuid> --format transcript
halbarad diagnostics show --latest --format events
halbarad diagnostics show --latest --format json --payload
```

- `list` shows recent sessions; `--json` emits a JSON array.
- `show` reads logical events only; it does not run the engine.
  - `transcript` reconstructs lines and prompts with `ServerOutputBuffer`.
  - `events` emits one human-readable line per logical event.
  - `json` emits JSONL, one object per event.
- Client-origin events are included by default; `--no-client` limits output to server events.
- `--payload` adds payload hex to events/JSON output.
- `--db` is a global session option accepting a path or SQLite URL; otherwise
  `[diagnostics] directory` in `config.toml` and the platform diagnostics path
  are used.

The read API exposes `SessionStore`, `SessionSummary`, and `ReplaySession` from
`halbarad-diagnostics`. The CLI does not run the engine or replay engine state.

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

Current `kind` values:

```text
application_data, negotiation, subnegotiation, compression, echo, charset,
gmcp_ready, gmcp_disabled, command, secret, error
```

Older journals may still contain `telnet_send` batch rows; the CLI keeps a
legacy display path for them, but the writer no longer emits that kind.

`application_data` is encoded application bytes; `preview` is the decoded,
ANSI-stripped text. `origin` is `server` for inbound and `client` for outbound.
`negotiation`, `command`, and `subnegotiation` can have either origin; client
events represent individual session-generated outbound frames. `secret` is a
redacted client-send marker. The `sessions` table is the sole lifecycle record;
there are no mirrored `session_start` / `session_end` events.

`meta` is per-kind JSON:

- `application_data`: `{ "ansi": bool, "encoding": "UTF-8" }`. The decoded,
  ANSI-stripped text lives in the separate `preview` column; `payload` remains
  exact.
- `negotiation`: `{ "command": "...", "option": "...", "option_byte": N }`.
- `subnegotiation`: `{ "option": "...", "option_byte": N }`, with
  `"module": "..."` added only when the option is GMCP and the payload begins
  with a non-empty module token. The raw payload stays in `payload`; it is not
  duplicated into metadata.
- `compression`: `{ "enabled": bool, "option": "...", "option_byte": N }`.
- `echo`: `{ "enabled": bool, "sga": bool }`.
- `charset`: `{ "encoding": "..." }`.
- `gmcp_ready`: `{ "advertised_specs": ["Core 1", ...] }`.
- `gmcp_disabled`: null.
- `command`: `{ "command": "..." }`.
- `secret`: `{ "redacted": true, "bytes": N, "channel": "line" }`.
- `error`: `{ "message": "..." }`.

GMCP module extraction happens in the diagnostics writer, not the connection
loop. `preview` remains null for all non-application observations.

`protocol_logical.payload_bytes` records the payload BLOB byte length;
`protocol_logical.gmcp_module` is populated only for GMCP subnegotiations with
a valid non-empty module token (for example `Room.Chars.Set`). The writer
maintains `sessions.event_count` and `sessions.payload_bytes` for completed
sessions and periodically for active sessions. `sessions.end_detail` is the
single caller-supplied session-end cause (`quit`, `disconnect`, `server_eof`,
`read_error`, `shutdown`, `reaped`, ...); `sessions.end_reason`
(`normal` or `error`) is derived from it so the two columns cannot conflict.

## Configuration

- User-facing `DiagnosticsConfig` lives in `UserConfig` (`[diagnostics]` in
  `config.toml`); `DiagnosticsOptions` is the resolved runtime form owned by
  `halbarad-diagnostics`.
- Per-journal flags; disabled journals are no-ops.
- SQLite path/URL first, Postgres URL later.
- Protocol secret input is redacted by default; raw secret journaling requires
  explicit opt-in when `ProtocolRawJournal` lands.
- `[diagnostics] enabled`, `directory`, `max_queue_events`, `retention_days`,
  `retention_sessions`, and `prune_on_startup` configure diagnostics; no
  Halbarad-specific diagnostics environment variables are read. Tracing-log
  filtering follows `RUST_LOG` (`EnvFilter` syntax, default `halbarad=debug`).
- `[diagnostics] enabled = false` disables runtime writes only; read-only
  `halbarad diagnostics` commands still resolve `[diagnostics] directory` or
  the platform diagnostics directory when `--db` is omitted.
- Default database lives in the diagnostics directory:
  `$XDG_CACHE_HOME/halbarad` or `~/.cache/halbarad` on Unix, and
  `%LOCALAPPDATA%\halbarad\diagnostics` on Windows.

## Retention

Retention is configured in user config and resolved into runtime options:

```rust
DiagnosticsConfig {
    retention_days: u64,               // default 30 days
    retention_sessions: usize,         // default 512
    prune_on_startup: bool,            // default true
    ..DiagnosticsConfig::default()
}

DiagnosticsOptions {
    retention_max_age: Duration,
    retention_max_sessions: usize,
    ..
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
  Close sets `ended_at`; `end_reason` is derived from the single
  `SessionEndDetail`. A crash leaves `ended_at NULL`, and the next startup marks
  it error-ended with `reaped`.
- **Session IDs:** integer internal primary key plus a unique UUIDv7 `uuid`
  external identity.
- **Meta encoding:** per-kind JSON text in SQLite, JSONB-compatible for
  Postgres.
- **Outbound Telnet frames:** emit one logical `negotiation`, `command`, or
  `subnegotiation` observation per frame with `origin = client`; the logical
  journal no longer stores encoded frame batches (`telnet_send` is legacy
  read-only data). Raw wire bytes belong to B-045.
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
- **Raw wire:** abandoned as B-045.
- **Postgres:** use SeaORM throughout; only revisit if a needed query is not
  expressible in SeaORM.
- **Session creation:** create the session row only after a successful connect;
  failed connects leave no session.
- **Shutdown:** graceful shutdown drains the queue and closes any open sessions
  with an error reason; forced termination leaves the session open until the
  next startup reaps it.
- **Tests:** in-memory SQLite for migrations, ordering, redaction, and writer
  behavior; temp-file SQLite for file database and post-shutdown reads.
- **Config:** user `[diagnostics]` settings in `config.toml`; defaults owned by
  `halbarad-config`, resolved into `DiagnosticsOptions`.
- **Diagnostics path:** `[diagnostics] directory` override; `enabled = false`
  disables runtime writes only, while read-only diagnostics commands still
  resolve the configured or platform database path.
- **Database path:** diagnostics directory (`$XDG_CACHE_HOME/halbarad` or
  `~/.cache/halbarad` on Unix; `%LOCALAPPDATA%\halbarad\diagnostics` on
  Windows).
- **Tracing log:** diagnostics directory; `halbarad-diagnostics.log`.
- **Read API:** expose SeaORM's `DatabaseConnection` and entities; callers use
  SeaORM queries directly.
- **Journal inspection:** read-only logical journal inspection via
  `diagnostics show` (B-047). Recorded TUI playback (B-055/B-056/B-057) and
  exact wire replay (B-045) are abandoned.

## Phases

1. Crate, config, no-op service, SeaORM setup, migrations, in-memory SQLite tests. Done.
2. Logical journaling in the connection adapter plus session lifecycle. Done.
3. SeaORM read access. Done.
4. Read-only logical journal inspection via `diagnostics show` (B-047)
   implemented.
5. Semantic/app event journal (B-056) and optional frame journal (B-057) abandoned.
6. Recorded TUI playback (B-055) and `ProtocolRawJournal` / exact wire replay
   (B-045) abandoned.
7. Postgres backend is unscoped future intent; no backlog item exists yet.

## Open questions

### API and journal inspection

- Transcript reconstruction semantics for `diagnostics show`.
- Recorded TUI playback fidelity is no longer an open question; the playback,
  semantic-journal, and frame-journal backlog items are abandoned.
