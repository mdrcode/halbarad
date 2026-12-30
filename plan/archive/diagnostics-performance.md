# Diagnostics Performance and Overhead

**Status:** archived · historical baseline; all mapped backlog items done;
active benchmark results live in
[`runbook/perf-testing.md`](../../runbook/perf-testing.md)
**Last updated:** 2026-12-15
**Related:** `../diagnostics.md`, `../../runbook/perf-testing.md`, backlog B-049–B-053

## Summary

Diagnostics emission is now split cleanly:

```text
connection thread:
  build owned ProtocolEvent
  move it into the journal queue

diagnostics worker:
  decode previews
  strip ANSI
  parse structured Telnet frames
  serialize meta once
  batch database inserts
```

The UI still performs its own decode and line assembly. That work is not
diagnostics overhead and stays on the connection thread.

## Current architecture

- `ProtocolLogicalJournal` implements `ProtocolEmitter`.
- Events carry owned `Bytes` payloads and typed `ProtocolMeta`.
- The connection does not build JSON, strip ANSI, or parse outbound frames.
- Emission is lazy: the connection does not build a `ProtocolEvent` when no emitter
  or session is attached.
- The diagnostics worker owns SQLite, migrations, retention, and prune.
- `Diagnostics::start` returns without waiting for SQLite.
- `Diagnostics::open` waits for worker readiness.
- `Diagnostics::flush` waits for queued writes.
- `Diagnostics::stats` exposes enqueue/write/drop/queue counters.
- Event inserts use `insert_many` batches of up to 100.
- Startup prune is delayed 30 seconds.

## Benchmark commands

Writer throughput:

```bash
cargo test --release --test perf measures_diagnostics_throughput -- --ignored --nocapture
```

Protocol event overhead:

```bash
cargo test --release --test perf measures_protocol_event_overhead -- --ignored --nocapture
```

Keypress latency under server flood:

```bash
HALBARAD_TEST_PERF_SAMPLES=30000 \
  cargo test --release --test perf measures_keypress_to_render_under_server_flood \
  -- --ignored --nocapture
```

This separate test reports
`pty_keypress_to_render_load_diagnostics_on_<rate>hz` and
`pty_keypress_to_render_load_diagnostics_off_<rate>hz`; it is not a
`halbarad::latency` trace metric.

## Writer throughput

Workload: 50,000 `application_data` events, 256-byte payload, JSON meta,
in-memory SQLite, queue pre-sized above the batch.

| Stage | Enqueue | Writer throughput |
|---|---:|---:|
| Baseline | 328–552 ns/event | 33.0k–34.0k events/s |
| After typed emission (B-050) | 92–152 ns/event | 32.8k–33.3k events/s |
| After batched inserts (B-051) | 127–175 ns/event | 265k–279k events/s |
| After worker isolation (B-049) | 103–140 ns/event | 285k–300k events/s |

The main-thread enqueue cost dropped roughly 3–5×. Writer throughput improved
roughly 8–9×.

## Protocol event overhead

Protocol-event-only benchmark: 100,000 events, no database.

| Event | ns/event | Allocations/event | Bytes/event |
|---|---:|---:|---:|
| application data + ANSI | 26–80 | 1.00 | 45–46 |
| `telnet_send` + frame | 46–97 | 2.00 | 35–43 |
| subnegotiation | 23–43 | 1.00 | 32–33 |
| secret marker | 2–4 | 0.00 | 0–1 |

The remaining allocations are payload ownership and the structured frame list,
not JSON or preview formatting.

## Keypress latency under server flood

Synthetic server floods lines at a configurable rate (default 1,000 lines/s)
while the PTY benchmark measures keypress-to-render.

| Mode | p50 | p95 | p99 |
|---|---:|---:|---:|
| diagnostics on | 272–459 µs | 716–924 µs | 772–2041 µs |
| diagnostics off | 211–229 µs | 439–465 µs | 510–606 µs |

A later all-perf run measured diagnostics on at p50 184 µs / p99 468 µs and
off at p50 190 µs / p99 371 µs. The synthetic flood is noisy.

The 2026-12-13 rate sweep (10/100/1,000 lines/s) shows release stays
sub-millisecond at p50 across all three rates; debug rises from ~3 ms at
10/100 Hz to ~68–109 ms at 1,000 Hz. Large flood sample counts belong in
release; the debug smoke is short. See `runbook/perf-testing.md`.

`pty_keypress_to_render` includes PTY input delivery, the shell loop, rendering,
terminal-emulator observation, and diagnostics. It is not diagnostics overhead.
Diagnostics enqueue itself is roughly 100 ns/event. The tail is the part to
watch.

## Remaining watch items

- Keypress tail under sustained server flood.
- Periodic retention is intentionally not implemented; completed-session prune
  runs once, 30 seconds after startup (`../diagnostics.md`).
- Worker exits after draining when the last handle is dropped; explicit
  `shutdown` still closes open sessions and waits for the queue.
- The benchmark tables above are historical baselines; use
  `runbook/perf-testing.md` for current measurements.

## Backlog mapping

- **B-049:** isolate runtime and schedule maintenance. Done.
- **B-050:** zero-copy typed emission path. Done.
- **B-051:** batch writer and single-pass serialization. Done.
- **B-052:** overhead benchmarks and instrumentation. Done.
- **B-053:** consolidate performance harnesses. Done.
