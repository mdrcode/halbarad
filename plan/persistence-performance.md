# Persistence Performance and Overhead

**Status:** assessment; implementation pending
**Related:** `plan/persistence.md`, backlog B-049–B-052

## Summary

Persistence is non-blocking, but the current capture path is not cheap on the
main thread. Every event does decode/formatting/JSON work, copies payloads, and
serializes its detail twice. The writer then inserts one row per event.

The target is:

```text
connection thread:
  construct owned event
  move event into channel

writer thread:
  decode previews
  strip ANSI
  parse Telnet frames
  serialize detail once
  batch database inserts
```

The UI still needs its own decode and line assembly. That work is not
persistence overhead and should stay where it is.

## Current main-thread work

### Inbound `application_data`

For each `TelnetEvent::Data` chunk:

1. `CharacterEncoding::decode` for the UI.
2. `String::from_utf8_lossy` for the persistence preview.
3. `strip_ansi`, which always allocates a new `String`.
4. `bytes.to_vec()` for the event payload.
5. `json!` builds a `serde_json::Value` map plus text/encoding strings.
6. `Command::size` calls `detail.to_string()`.
7. `mpsc::try_send` moves the command.

### Outbound `application_data`

For `send_line` / `send_bytes`:

1. Encode text to the negotiated charset.
2. `strip_ansi` for the preview.
3. Clone the encoded bytes into the event payload.
4. Build a JSON `Value`.
5. Serialize that value again for queue-size accounting.
6. Encode Telnet escaping and write.

### `telnet_send`

1. Clone frame bytes into the event payload.
2. Writer parses the frames and builds JSON.

### `subnegotiation`

1. Clone payload into the event.
2. Build lossy text and package strings.
3. Build a JSON `Value`.
4. Serialize it again for queue-size accounting.
5. The payload is also moved into `ConnectionEvent`, so both consumers hold
   copies.

### `send_gmcp`

1. Copy message bytes into the event.
2. Build package/text strings.
3. Build and serialize JSON for queue-size accounting.

## Main-thread overhead

| Cost | Location | Notes |
|---|---|---|
| Payload copy | connection | `bytes.clone()` / `to_vec()` per event |
| ANSI strip | connection | always allocates a new string |
| UTF-8 preview | connection | `from_utf8_lossy` + string handling |
| JSON tree | connection | `serde_json::Value` per event |
| JSON serialization | connection | `Command::size` calls `detail.to_string()` |
| JSON serialization again | writer | `write_batch` serializes detail again |
| Dynamic dispatch | connection | one `ProtocolSink::record` call |
| Channel send | connection | `mpsc::try_send` |

The worst item is the double JSON serialization. The second worst is building a
JSON tree on the connection thread at all.

## Writer overhead

- One SeaORM `INSERT` per event inside a transaction.
- `enrich_event` parses `telnet_send` frames.
- `serde_json::to_string` per event.
- `now_micros` per event.
- `seq` maintained in memory per session.
- Session start/end updates are separate rows.

Batching currently limits transaction count, but not statement count.

## Startup and maintenance

- `Persist::open` connects, configures, and migrates on the shell runtime before
  the MUD connection starts.
- Writer and prune are spawned on the same current-thread runtime.
- Prune now reads only `sessions`, which is good, but deletion and vacuum still
  run on the UI runtime.
- Migrations are cheap today but can become table rewrites later.

## Target design

### 1. Owned, typed events

```rust
pub struct ProtocolEvent {
    pub origin: Origin,
    pub kind: ProtocolKind,
    pub payload: Option<Bytes>,
    pub detail: Option<ProtocolDetail>,
}

pub enum ProtocolDetail {
    ApplicationData { encoding: CharacterEncoding },
    TelnetSend,
    Negotiation { command: Negotiation, option: TelnetOption },
    Subnegotiation { option: TelnetOption },
    Compression { enabled: bool, option: TelnetOption },
    Echo { enabled: bool, sga: bool },
    Charset { encoding: CharacterEncoding },
    Command { command: TelnetCommand },
    Secret { bytes: usize, channel: &'static str },
    Error { message: String },
}
```

No `serde_json` in the connection crate. No preview strings on the connection
thread.

### 2. Move, do not copy

- Use `bytes::Bytes` for payloads.
- Convert `Vec<u8>` with `Bytes::from(vec)` so the allocation moves.
- Move `TelnetEvent::Data` / `Send` payloads into the event.
- For `subnegotiation`, share the payload between UI and persistence with
  `Bytes`/`Arc` instead of cloning.
- `Command::size` uses payload length plus a fixed metadata estimate; it never
  serializes.

### 3. Writer owns formatting

- Decode application data using the event encoding.
- Strip ANSI in the writer.
- Derive GMCP package/text in the writer.
- Parse `telnet_send` frames in the writer.
- Serialize `ProtocolDetail` once, directly to the stored string.

### 4. Batch inserts

- Collect event `ActiveModel`s per transaction.
- Use `insert_many` in bounded chunks.
- Keep session start/end updates ordered relative to event batches.

### 5. Isolate startup and maintenance

- Dedicated persistence OS thread with its own Tokio runtime.
- Connection can start while the writer opens/migrates, with a bounded startup
  queue.
- Prune after startup, never during `Persist::open`.
- Expose readiness/health.

## B-050 status

Implemented. `ProtocolEvent` now carries owned `Bytes` payloads and typed
`ProtocolDetail` values. The connection no longer builds JSON or strips ANSI;
the writer performs decoding, preview formatting, and detail serialization.
`telnet_send` frames remain structured and are serialized by the writer.

## Baseline (2026-12-10)

Command:

```bash
cargo test --release --test perf measures_persistence_throughput -- --ignored --nocapture
```

Workload: 50,000 `application_data` events, 256-byte payload, JSON detail,
in-memory SQLite, queue pre-sized above the batch.

Five runs:

| Metric | Range |
|---|---:|
| Enqueue | 328–552 ns/event |
| Enqueue batch | 16–28 ms |
| Writer drain | 1.45–1.49 s |
| Total | 1.47–1.51 s |
| Throughput | 33.0k–34.0k events/s |

This baseline includes event construction, payload allocation, JSON detail,
queue-size serialization, and channel enqueue. It does not include the
connection's ANSI stripping or charset decode, so the real capture path is
higher.

## After B-050

Five runs with the typed `Bytes` + `ProtocolDetail` capture path:

| Metric | Range | Baseline |
|---|---:|---:|
| Enqueue | 92–152 ns/event | 328–552 ns/event |
| Enqueue batch | 4.6–7.6 ms | 16–28 ms |
| Writer drain | 1.50–1.52 s | 1.45–1.49 s |
| Total | 1.50–1.52 s | 1.47–1.51 s |
| Throughput | 32.8k–33.3k events/s | 33.0k–34.0k events/s |

The main-thread enqueue cost dropped roughly 3.5×. Writer drain increased
slightly because formatting, decoding, and ANSI stripping moved there. That is
the intended trade.

## After B-051

Five runs with `insert_many` batches of up to 100 events:

| Metric | Range | After B-050 | Baseline |
|---|---:|---:|---:|
| Enqueue | 127–175 ns/event | 92–152 ns/event | 328–552 ns/event |
| Enqueue batch | 6.4–8.8 ms | 4.6–7.6 ms | 16–28 ms |
| Writer drain | 173–180 ms | 1.50–1.52 s | 1.45–1.49 s |
| Total | 179–188 ms | 1.50–1.52 s | 1.47–1.51 s |
| Throughput | 265k–279k events/s | 32.8k–33.3k events/s | 33.0k–34.0k events/s |

Batching removed the per-row statement overhead. Writer throughput improved
roughly 8× over the post-B-050 path.

## After B-049

Five runs with the persistence worker on its own OS thread:

| Metric | Range | After B-051 |
|---|---:|---:|
| Enqueue | 103–140 ns/event | 127–175 ns/event |
| Enqueue batch | 5.2–7.0 ms | 6.4–8.8 ms |
| Writer drain | 162–168 ms | 173–180 ms |
| Total | 167–175 ms | 179–188 ms |
| Throughput | 285k–300k events/s | 265k–279k events/s |

The worker thread also owns migrations, prune, and the database connection.
Prune is delayed 30 seconds after startup instead of running during open.

## B-052 results

Capture-only benchmark (`tests/perf/capture.rs`), 100k events, no database:

| Event | ns/event | Allocations/event | Bytes/event |
|---|---:|---:|---:|
| application data + ANSI | 26–80 | 1.00 | 45–46 |
| `telnet_send` + frame | 46–97 | 2.00 | 35–43 |
| subnegotiation | 23–43 | 1.00 | 32–33 |
| secret marker | 2–4 | 0.00 | 0–1 |

Frame timing under a 1 ms synthetic line flood (`tests/perf/pty.rs`), three
runs:

| Mode | p50 | p95 | p99 |
|---|---:|---:|---:|
| persistence on | 272–459 µs | 716–924 µs | 772–2041 µs |
| persistence off | 211–229 µs | 439–465 µs | 510–606 µs |

Persistence adds measurable tail latency under a synthetic flood. The
`keypress_to_render` p50 stayed under one millisecond, but that number includes
PTY input delivery, the shell event loop, rendering, and terminal-emulator
observation; it is not persistence overhead. Persistence enqueue itself is
roughly 100 ns/event. A later all-perf run measured total p50 184 µs / p99
468 µs with persistence and p50 190 µs / p99 371 µs without it, so the
synthetic flood is noisy. The tail is the part to watch.

## Measurement plan

Before and after B-050/B-051:

- Capture-only benchmark: construct and enqueue N events with no database.
- Measure allocations per event.
- Measure p50/p99 main-thread time for `record`.
- Measure writer throughput with batches of 1/100/500 events.
- Measure UI frame time while a large session is written.
- Verify queue-overflow behavior under load.

## Recommended sequence

1. **B-052 — baseline measurements.** Establish capture cost, allocation counts,
   writer throughput, and UI frame impact before changing the hot path.
2. **B-046 — structured outbound frames.** Small, isolated change that removes
   writer-side re-parsing of `telnet_send`.
3. **B-050 — zero-copy typed capture.** Core main-thread win: owned `Bytes`,
   typed detail, no JSON/ANSI/preview work in the connection.
4. **B-051 — batch writer and single-pass serialization.** Depends on B-050's
   typed detail; improve database throughput next.
5. **B-049 — isolate runtime and schedule maintenance.** Move the now-leaner
   writer and prune off the UI runtime, then add startup readiness and migration
   tests.
6. **B-052 again — re-measure and compare.**

If startup/migration latency is more urgent than per-event capture jank, move
B-049 ahead of B-050. The two are independent. Prefer splitting B-049 into a
writer/prune-thread step and a startup-readiness/migration step if it grows.

## Backlog mapping

- **B-049:** isolate runtime and schedule maintenance.
- **B-050:** zero-copy typed capture path.
- **B-051:** batch writer and single-pass detail serialization.
- **B-052:** persistence overhead benchmarks and instrumentation.
