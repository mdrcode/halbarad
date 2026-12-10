# Persistence

**Status:** accepted direction; logical-first
**Related:** `plan/backlog.md` B-044/B-045, `plan/seams.md`
**Proposed crate:** `crates/halbarad-persist`

## Goal

Provide a local store for audit, debugging, analysis, and replay. The first
capture mode is `protocol_logical`: a decoded protocol event stream. Exact raw
wire capture is deferred.

## Scope

### Now: `protocol_logical`

- New `halbarad-persist` crate.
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
```

- Disabled configuration returns a no-op handle.
- `record` uses a queue and never blocks the shell.
- The writer task batches inserts into transactions.
- `shutdown().await` drains the queue and closes the session.
- Database failure logs and disables persistence, not the MUD session.

## Draft schema

```text
sessions                              -- client connection lifetime; shared by all datasets
  id              TEXT PRIMARY KEY       -- UUIDv7
  started_at      INTEGER NOT NULL       -- unix microseconds
  ended_at        INTEGER
  endpoint        TEXT NOT NULL
  client_version  TEXT NOT NULL
  capture         TEXT NOT NULL          -- JSON flags

protocol_events
  id              INTEGER PRIMARY KEY
  session_id      TEXT NOT NULL REFERENCES sessions(id)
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
echo, charset, gmcp_ready, gmcp_disabled, secret, error, session_start,
session_end
```

`application_data` is decoded application bytes; `origin` is `server` for
inbound and `client` for outbound. `telnet_send` is an encoded, uncompressed
outbound Telnet frame. `secret` is a redacted client-send marker. `local` is for
session lifecycle and client-local errors. Session lifecycle is mirrored into
the event stream as `session_start` / `session_end`; the `sessions` table remains
the authoritative lifecycle record.

`detail` is per-kind JSON:

- `application_data`: `{ "text": "...", "ansi": bool, "encoding": "UTF-8" }`.
  `text` is a decoded preview with ANSI/control sequences stripped; `payload`
  remains exact.
- `telnet_send`: `{ "frames": [...] }` plus `parse_error` on failure.
- `subnegotiation`: `{ "option": "...", "package": "...", "text": "..." }`.
- `negotiation`: `{ "command": "...", "option": "..." }`.
- `secret`: `{ "redacted": true, "bytes": N, "channel": "line" }`.

`telnet_send` frame parsing happens in the background persistence writer. If
parsing fails, the raw frame is retained and `parse_error` is recorded.

## Configuration

- Central `PersistConfig`.
- Per-dataset capture flags; disabled datasets are no-ops.
- SQLite path/URL first, Postgres URL later.
- `protocol_raw` is deferred and off.
- Secret sends are redacted by default; raw secret capture requires explicit
  opt-in when `protocol_raw` lands.

## Retention

Retention is fully configurable through `RetentionConfig`:

```rust
RetentionConfig {
    max_age: Duration,       // default 7 days
    max_bytes: u64,          // default 1 GiB
    prune_on_startup: bool,  // default true
    vacuum: VacuumPolicy,    // incremental, after pruning
}
```

- One SQLite database in the platform data directory.
- Keep the newest sessions within both configured limits.
- Prune oldest completed sessions; never prune the active session.
- SQLite WAL mode plus incremental vacuum after pruning.
- Never block the shell on pruning or vacuuming.

## Decisions

- **Default:** capture `protocol_logical` for real MUD connections; off for
  demo/in-memory.
- **Secrets:** redact client secret sends by default.
- **Backpressure:** unbounded queue for now; track queue depth and disable
  capture on memory pressure. This is the main operational risk.
- **First slice:** storage plus query/read API.
- **Event shape:** one generic `protocol_events` table.
- **Session lifecycle:** mirrored as `session_start` / `session_end` events
  (`origin = local`); the `sessions` table remains authoritative.
- **Session IDs:** UUIDv7 text.
- **Detail encoding:** per-kind JSON text in SQLite, JSONB-compatible for
  Postgres.
- **`telnet_send`:** store frame bytes plus parsed frame metadata; parse in the
  background writer, never the connection hot path.
- **`application_data`:** store decoded logical bytes; `detail.text` is an
  ANSI-stripped preview.
- **Outbound GMCP:** stored as `subnegotiation` with `option = GMCP`.
- **Secrets:** `secret` event with null payload and redaction metadata.
- **Session granularity:** one session per connection. A session is exactly one
  client connection lifetime, from connect to close. It is not an app run or a
  user identity. Reconnecting creates a new session. If app-level grouping is
  needed later, add an `app_runs` table and link sessions to it.
- **Retention:** configurable; defaults are 7 days and 1 GiB.
- **Raw wire:** deferred as B-045.

## Phases

1. Crate, config, no-op facade, SeaORM setup, migrations, in-memory SQLite tests.
2. Logical capture in the connection adapter plus session lifecycle.
3. Query/read API.
4. Semantic/app event capture and analysis tables.
5. Postgres backend.
6. Optional `protocol_raw` capture and exact replay tooling.

## Open questions

### Runtime and operations

- Unbounded queue memory cap and the threshold that disables capture.
- SQLite multi-process/locking behavior and busy-timeout policy.
- Disk-full/corrupt-database failure policy and status reporting.
- Session end on crash, failed connect, and forced shutdown.
- Retention size accounting: database file size vs logical payload bytes.
- Config source, database path, and file permissions.

### API and replay

- Query/read API shape and pagination.
- Logical replay semantics and when to add a replay CLI.
- Postgres compatibility and migration strategy.
- Test strategy for in-memory SQLite, redaction, ordering, and retention.
