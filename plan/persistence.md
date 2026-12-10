# Persistence

**Status:** B-044 implemented; logical-first
**Related:** `plan/backlog.md` B-044/B-045, `plan/persistence-performance.md`, `plan/seams.md`
**Crate:** `crates/halbarad-persist`

## Goal

Provide a local store for audit, debugging, analysis, and replay. The first
capture mode is `protocol_logical`: a decoded protocol event stream. Exact raw
wire capture is deferred.

## Scope

### Now: `protocol_logical`

- `halbarad-persist` crate.
- `Persist` facade with a cheap cloneable handle.
- SQLite via SeaORM and migrations.
- One session per connection.
- Session metadata plus logical protocol events.
- Background writer task; gameplay never waits on the database.
- Query/read API; no replay CLI yet.

### Deferred: `protocol_raw`

Exact socket-boundary bytes for wire-accurate replay and low-level protocol
debugging. Kept as backlog B-045. It is a separate opt-in capture mode, not the
default storage foundation.

## Logical capture boundary

Capture at the connection/protocol boundary:

- inbound `TelnetEvent`s after MCCP/Telnet decoding
- outbound negotiation, subnegotiation, compression, echo, and charset events
- outbound application data from `send_line`, `send_bytes`, and `send_gmcp`
- session lifecycle
- origin (`server`, `client`, or `local`), monotonic sequence, and timestamp

This preserves protocol semantics without promising exact compression bytes,
IAC escaping, fragmentation, or wire replay.

## Facade

```rust
let persist = Persist::open(PersistConfig {
    database_url: "sqlite://halbarad.db".into(),
    capture: CaptureConfig {
        protocol_logical: true,
        protocol_raw: false,
    },
    retention: RetentionConfig::default(),
    ..Default::default()
}).await?;

connection.set_protocol_sink(persist.clone());
persist.db(); // SeaORM DatabaseConnection for callers
```

- Disabled configuration returns a no-op handle.
- `record` uses a queue and never blocks the shell.
- The writer task batches inserts into transactions.
- `shutdown().await` drains the queue and closes the session.
- Database failure logs and disables persistence, not the MUD session.

## Draft schema

```text
sessions                              -- client connection lifetime; shared by all datasets
  id              INTEGER PRIMARY KEY    -- internal row id
  uuid            TEXT NOT NULL UNIQUE   -- UUIDv7 external identity
  started_at      INTEGER NOT NULL       -- unix microseconds
  ended_at        INTEGER
  end_reason      TEXT                   -- normal | error | NULL (unclean)
  endpoint        TEXT NOT NULL
  client_version  TEXT NOT NULL
  capture         TEXT NOT NULL          -- JSON flags

protocol_logical
  id              INTEGER PRIMARY KEY
  session_id      INTEGER NOT NULL REFERENCES sessions(id)
  seq             INTEGER NOT NULL       -- per session, monotonic
  origin          TEXT NOT NULL          -- 'server' | 'client' | 'local'
  recorded_at     INTEGER NOT NULL       -- unix microseconds
  kind            TEXT NOT NULL
  payload         BLOB                   -- application bytes or JSON
  detail          TEXT                   -- optional JSON metadata
  UNIQUE(session_id, seq)
```

Initial `kind` values:

```text
application_data, telnet_send, negotiation, subnegotiation, compression,
echo, charset, gmcp_ready, gmcp_disabled, command, secret, error
```

`application_data` is decoded application bytes; `origin` is `server` for
inbound and `client` for outbound. `telnet_send` is an encoded, uncompressed
outbound Telnet frame. `secret` is a redacted client-send marker. `local` is for
client-local errors. The `sessions` table is the sole lifecycle record; there are
no mirrored `session_start` / `session_end` events.

`detail` is per-kind JSON:

- `application_data`: `{ "text": "...", "ansi": bool, "encoding": "UTF-8" }`.
  `text` is a decoded preview with ANSI/control sequences stripped; `payload`
  remains exact.
- `telnet_send`: `{ "frames": [...] }` from structured outbound frames.
- `subnegotiation`: `{ "option": "...", "package": "...", "text": "..." }`.
- `negotiation`: `{ "command": "...", "option": "..." }`.
- `secret`: `{ "redacted": true, "bytes": N, "channel": "line" }`.

`telnet_send` frames are emitted structurally by `TelnetSession`; the writer
only serializes their metadata. The encoded bytes remain the payload.

## Configuration

- Central `PersistConfig`.
- Per-dataset capture flags; disabled datasets are no-ops.
- SQLite path/URL first, Postgres URL later.
- `protocol_raw` is deferred and off.
- Secret sends are redacted by default; raw secret capture requires explicit
  opt-in when `protocol_raw` lands.
- Env vars plus defaults for B-044; config file later.
- `HALBARAD_DB` overrides the database path; `HALBARAD_PERSIST=0` disables
  persistence. `HALBARAD_RETENTION_DAYS` and
  `HALBARAD_RETENTION_SESSIONS` override retention.
- Default database lives in the platform data directory.
- Create the data directory with mode `0700` and the database with `0600` on
  Unix.

## Retention

Retention is fully configurable through `RetentionConfig`:

```rust
RetentionConfig {
    max_age: Duration,       // default 7 days
    max_sessions: usize,     // default 100
    prune_on_startup: bool,  // default true
    vacuum: VacuumPolicy,    // incremental, after pruning
}
```

- One SQLite database in the platform data directory.
- Prune only completed sessions; never prune the active session.
- Never delete individual events or split a session during pruning.
- Always keep the newest completed session.
- Keep the newest `max_sessions` completed sessions.
- Apply `max_age` to completed sessions, but never remove the newest.
- Delete older sessions whole, in a transaction, then run incremental vacuum.
- No per-session byte accounting and no event scans.
- Run pruning in a background task at startup; never block the shell.

## Decisions

- **Default:** capture `protocol_logical` for real MUD connections; off for
  demo/in-memory.
- **Secrets:** redact client secret sends by default.
- **Backpressure:** cap the queue at 64 MiB or 100k events, whichever comes
  first. On overflow, disable capture for the session and log.
- **First slice:** storage, logical capture, retention, and SeaORM reads.
- **Event shape:** one `protocol_logical` table; `protocol_raw` is a separate
  future table.
- **Session lifecycle:** `sessions` table only; no mirrored lifecycle events.
  Normal/error close sets `ended_at` and `end_reason`; a crash leaves
  `ended_at NULL`, which reads as unclean.
- **Session IDs:** integer internal primary key plus a unique UUIDv7 `uuid`
  external identity.
- **Detail encoding:** per-kind JSON text in SQLite, JSONB-compatible for
  Postgres.
- **`telnet_send`:** store frame bytes plus structured outbound frame metadata
  emitted by `TelnetSession`; no writer-side re-parsing.
- **`application_data`:** store decoded logical bytes; `detail.text` is an
  ANSI-stripped preview.
- **Outbound GMCP:** stored as `subnegotiation` with `option = GMCP`.
- **Secrets:** `secret` event with null payload and redaction metadata.
- **Session granularity:** one session per connection. A session is exactly one
  client connection lifetime, from connect to close. It is not an app run or a
  user identity. Reconnecting creates a new session. If app-level grouping is
  needed later, add an `app_runs` table and link sessions to it.
- **SQLite:** one writer per process, WAL mode, `busy_timeout = 5s`.
- **Database failure:** log, disable capture, keep the MUD session alive.
- **Worker isolation:** `Persist::start` spawns a dedicated OS thread with its
  own current-thread runtime. Migrations, writer, and prune run there.
  `Persist::open` waits for readiness; `Persist::start` does not.
- **Maintenance:** startup prune is delayed 30 seconds. `Persist::flush` waits
  for queued writes; `is_ready` exposes worker readiness.
- **Retention:** age plus session count; keep the newest completed session
  unconditionally; defaults are 7 days and 100 sessions.
- **Raw wire:** deferred as B-045.
- **Postgres:** use SeaORM throughout; only revisit if a needed query is not
  expressible in SeaORM.
- **Session creation:** create the session row only after a successful connect;
  failed connects leave no session.
- **Shutdown:** graceful shutdown drains the queue and sets `ended_at`;
  forced termination leaves the session unclean.
- **Tests:** in-memory SQLite for migrations, ordering, redaction, and writer
  behavior; temp-file SQLite for retention and vacuum.
- **Config:** env vars plus `PersistConfig` defaults; config file later.
- **Database path:** platform data directory, `HALBARAD_DB` override.
- **Permissions:** data directory `0700`, database `0600` on Unix.
- **Text encoding:** SQLite database encoding is explicitly UTF-8 before
  migrations. `detail` and other text columns store UTF-8 JSON/text; `payload`
  stays a BLOB so raw bytes are never encoding-transformed.
- **Read API:** expose SeaORM's `DatabaseConnection` and entities; callers use
  SeaORM queries directly.
- **Replay:** deferred; storage and SeaORM reads first.

## Phases

1. Crate, config, no-op facade, SeaORM setup, migrations, in-memory SQLite tests. Done.
2. Logical capture in the connection adapter plus session lifecycle. Done.
3. SeaORM read access. Done.
4. Semantic/app event capture and analysis tables.
5. Postgres backend.
6. Optional `protocol_raw` capture and exact replay tooling.

## Open questions

### API and replay

- Logical replay semantics and when to add a replay CLI.
