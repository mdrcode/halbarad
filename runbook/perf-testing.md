# Performance Testing

**Status:** active
**Related:** `../plan/backlog.md`, `../plan/seams.md`, `headless-harness.md`

## Purpose

Repeatable latency measurements for the interactive shell. Two layers:

1. A PTY synthetic benchmark for `keypress_to_render`.
2. Trace metrics from a shell session, demo or real MUD, for `submit_to_send`,
   `frame_render`, and `server_event_to_render`.

## Quick run

```sh
./runbook/perf-testing.sh
```

Requires `cargo`, `python3`, and `tmux`. The script builds the selected profile,
runs the synthetic benchmark, runs an automated demo session with latency
tracing, and prints percentiles. It defaults to debug. The trace log is kept at
the path printed at the end; set `HALBARAD_PERF_LOG` to choose it.

```sh
./runbook/perf-testing.sh --release
```

Use `--debug` to select debug explicitly.

## Synthetic benchmark

`tests/perf/pty.rs::measures_keypress_to_render_timing` is an ignored, manual PTY
benchmark. It measures keypress to composer render, with no server involvement.

```sh
cargo test --test perf measures_keypress_to_render_timing -- --ignored --nocapture
```

Both PTY timing benchmarks default to 30 samples. Set `HALBARAD_PERF_SAMPLES`
to increase the sample count for more stable tail percentiles:

```sh
HALBARAD_PERF_SAMPLES=5000 \
  cargo test --release --test perf measures_frame_timing_under_diagnostics_load \
  -- --ignored --nocapture
```

Diagnostics journal writer throughput lives in `tests/perf/diagnostics.rs`:

```sh
cargo test --release --test perf measures_diagnostics_throughput -- --ignored --nocapture
```

Emission-only allocation/timing:

```sh
cargo test --release --test perf measures_emission_allocations -- --ignored --nocapture
```

Diagnostics-load frame timing:

```sh
cargo test --release --test perf measures_frame_timing_under_diagnostics_load -- --ignored --nocapture
```

It reports `keypress_to_render` with `p50_duration_us`, `p95_duration_us`,
`p99_duration_us`, and `max_duration_us`.

This includes PTY input delivery, the shell event loop, frame render, and
terminal-emulator observation. It is not an app-only render measurement; compare
numbers only within the same build profile.

## Trace metrics

Target: `halbarad::latency`  
Level: `trace`  
Unit field: `duration_us`

| Metric | Start | End |
|---|---|---|
| `submit_to_send` | Submit key recognized | All outgoing input sends complete |
| `server_event_to_render` | Server text/prompt event arrives | The resulting frame is flushed |
| `frame_render` | Dirty frame begins | The frame is flushed |

`frame_render` includes frame construction, optional resize, terminal writes,
and flush. It is a diagnostic breakdown; `server_event_to_render` is the
client-side end-to-end value.

```text
metric="submit_to_send" duration_us=... lines=... secret=...
metric="server_event_to_render" duration_us=... event_kind="prompt"|"line"|"raw_line"
metric="frame_render" duration_us=... rows=...
```

`event_kind=prompt` is a live server prompt, `line` is a completed server line,
and `raw_line` is the generic/demo connection line.

Record manually with:

```sh
HALBARAD_LOG=/tmp/halbarad-latency.log \
RUST_LOG=halbarad::latency=trace \
./target/debug/halbarad
```

Play normally, then quit. Parse the log with the same summary used by
`runbook/perf-testing.sh`.

For a real MUD, pass its endpoint:

```sh
HALBARAD_LOG=/tmp/halbarad-latency.log \
RUST_LOG=halbarad::latency=trace \
./target/debug/halbarad mud.example:4000
```

`server_event_to_render` measures application handling through frame flush; it
does not include network RTT or the MUD's own processing time.

## Results table

Run both profiles, then record the results in one table. All values are
microseconds. Use one row per metric; append the event kind to
`server_event_to_render`.

```sh
./runbook/perf-testing.sh --debug
./runbook/perf-testing.sh --release
```

Latest run (2026-12-09):

| Metric | n | Debug p50 | Debug p95 | Debug p99 | Debug max | Release p50 | Release p95 | Release p99 | Release max |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `keypress_to_render` | 30 | 3046 | 5120 | 5550 | 5550 | 259 | 398 | 526 | 526 |
| `frame_render` | 32 | 641 | 845 | 891 | 891 | 73 | 228 | 243 | 243 |
| `server_event_to_render:raw_line` | 2 | 912 | 1174 | 1174 | 1174 | 93 | 182 | 182 | 182 |
| `submit_to_send` | 2 | 733 | 878 | 878 | 878 | 66 | 144 | 144 | 144 |

`p99 == max` when `n` is small. Do not compare values across profiles.

## Rules

- Emit instrumentation through `tracing` only.
- Guard clock reads with `tracing::enabled!(target: "halbarad::latency", TRACE)`.
- Use monotonic `Instant`.
- `server_event_to_render` measures only user-visible server text/prompt events.
- Do not add per-phase metrics unless a concrete diagnosis needs them.
- Do not compare the synthetic PTY number directly with trace numbers; they
  measure different boundaries.
