# Diagnostics

**Status:** B-044 implemented; logical protocol journal
**Related:** `plan/backlog.md` B-044/B-045, `plan/diagnostics-performance.md`, `plan/seams.md`
**Crate:** `crates/halbarad-diagnostics`

## Goal

Provide a local diagnostic record of how Halbarad sessions and the application
have behaved. The first journal is `ProtocolLogicalJournal`: a decoded protocol
event stream. Exact raw wire journaling is deferred.

This crate is for diagnostics, not general user-data persistence. Completion
history, aliases, macros, and preferences belong in separate stores.

## Scope

### Now: `ProtocolLogicalJournal`

- `halbarad-diagnostics` crate.
- `Diagnostics` service with a cheap cloneable handle.
- SQLite via SeaORM and migrations.
- One session per connection.
- Session metadata plus logical protocol events.
- Background worker; gameplay never waits on the database.
- SeaORM read access; no replay CLI yet.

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
- origin (`server`, `client`, or `local`), monotonic sequence, and timestamp

This preserves protocol semantics without promising exact compression bytes,
IAC escaping, fragmentation, or wire replay.

## Service

```rust
let diagnostics = Diagnostics::start(DiagnosticsConfig {
    database_url: "sqlite://halbarad.db".into(),
    journal: JournalConfig {
        logical: true,
        raw: false,
        redact_gmcp_auth: true,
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
  journal         TEXT NOT NULL          -- JSON flags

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

`application_data` is encoded application bytes; `detail.text` is the decoded
preview. `origin` is `server` for inbound and `client` for outbound.
`telnet_send` is an encoded, uncompressed outbound Telnet frame. `secret` is a
redacted client-send marker. The `sessions` table is the sole lifecycle record;
there are no mirrored `session_start` / `session_end` events.

`detail` is per-kind JSON:

- `application_data`: `{ "text": "...", "ansi": bool, "encoding": "UTF-8" }`.
  `text` is a decoded preview with ANSI/control sequences stripped; `payload`
  remains exact.
- `telnet_send`: `{ "frames": [...] }` from structured outbound frames.
- `subnegotiation`: `{ "option": "...", "package": "...", "text": "..." }`;
  sensitive GMCP login/auth packages store `{ "redacted": true, "bytes": N }`
  and a null payload by default.
- `negotiation`: `{ "command": "...", "option": "..." }`.
- `secret`: `{ "redacted": true, "bytes": N, "channel": "line" }`.

`telnet_send` frames are emitted structurally by `TelnetSession`; the worker
only serializes their metadata. The encoded bytes remain the payload.

## Configuration

- Central `DiagnosticsConfig`.
- Per-journal flags; disabled journals are no-ops.
- SQLite path/URL first, Postgres URL later.
- `JournalConfig.raw` is deferred and off.
- Secret sends are redacted by default. Sensitive GMCP login/auth
  subnegotiations are redacted by default via
  `JournalConfig.redact_gmcp_auth`; raw secret journaling requires explicit opt-in
  when `ProtocolRawJournal` lands.
- Env vars plus defaults for B-044; config file later.
- `HALBARAD_DB` overrides the database path; `HALBARAD_DIAGNOSTICS=0` disables
  diagnostics.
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
    vacuum: bool,            // incremental, after pruning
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
- Prune stale open sessions at startup, before the first new session.
- Run completed-session pruning in a background task at startup; never block the
  shell.

## Decisions

- **Default:** journal `ProtocolLogicalJournal` for real MUD connections; off for
  demo/in-memory.
- **Secrets:** redact client secret sends and sensitive GMCP login/auth
  subnegotiations by default.
- **Backpressure:** cap the queue at 64 MiB or 100k events, whichever comes
  first. On overflow, disable journaling for the session and log. Lifecycle
  `End` and `Shutdown` commands bypass the disabled flag; shutdown closes any
  still-open sessions with an error reason.
- **First slice:** storage, logical journaling, retention, and SeaORM reads.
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
  emitted by `TelnetSession`; no worker-side re-parsing.
- **`application_data`:** store encoded application bytes; `detail.text` is a
  decoded, ANSI-stripped preview.
- **Outbound GMCP:** stored as `subnegotiation` with `option = GMCP`; sensitive
  auth/login packages are redacted by default.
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
- **Maintenance:** stale open sessions are pruned before readiness; completed
  sessions are pruned 30 seconds after startup. `Diagnostics::flush` waits for
  queued writes; `is_ready` exposes worker readiness.
- **Retention:** age plus session count; keep the newest completed session
  unconditionally; defaults are 7 days and 100 sessions.
- **Raw wire:** deferred as B-045.
- **Postgres:** use SeaORM throughout; only revisit if a needed query is not
  expressible in SeaORM.
- **Session creation:** create the session row only after a successful connect;
  failed connects leave no session.
- **Shutdown:** graceful shutdown drains the queue and closes any open sessions
  with an error reason; forced termination leaves the session unclean until the
  next startup stale-session prune.
- **Tests:** in-memory SQLite for migrations, ordering, redaction, and writer
  behavior; temp-file SQLite for file permissions and post-shutdown reads.
- **Config:** env vars plus `DiagnosticsConfig` defaults; config file later.
- **Database path:** platform data directory, `HALBARAD_DB` override.
- **Permissions:** data directory `0700`, database `0600` on Unix.
- **Read API:** expose SeaORM's `DatabaseConnection` and entities; callers use
  SeaORM queries directly.
- **Replay:** deferred; storage and SeaORM reads first.

## Phases

1. Crate, config, no-op service, SeaORM setup, migrations, in-memory SQLite tests. Done.
2. Logical journaling in the connection adapter plus session lifecycle. Done.
3. SeaORM read access. Done.
4. Semantic/app event journals and analysis tables.
5. Postgres backend.
6. Optional `ProtocolRawJournal` and exact replay tooling.

## Open questions

### API and replay

- Logical replay semantics and when to add a replay CLI.
