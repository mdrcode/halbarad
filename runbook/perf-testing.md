# Performance Testing

**Status:** active
**Related:** `../plan/backlog.md`, `../plan/seams.md`, `headless-harness.md`

## Purpose

Repeatable latency measurements for the interactive shell. Two layers:

1. A PTY synthetic benchmark for `keypress_to_render`.
2. Trace metrics from a real shell session for `input_latency`,
   `render_latency`, and `server_latency`.

## Quick run

```sh
./runbook/perf-testing.sh
```

Requires `cargo`, `python3`, and `tmux`. The script builds the binary, runs the
synthetic benchmark, runs an automated demo session with latency tracing, and
prints percentiles. The trace log is kept at the path printed at the end; set
`HALBARAD_PERF_LOG` to choose it.

## Synthetic benchmark

`tests/tui_pty.rs::measures_keypress_to_render_timing` is an ignored, manual PTY
benchmark. It measures keypress to composer render, with no server involvement.

```sh
cargo test --test tui_pty measures_keypress_to_render_timing -- --ignored --nocapture
```

It reports `keypress_to_render` with `p50_duration_us`, `p95_duration_us`,
`p99_duration_us`, and `max_duration_us`.

This includes PTY input delivery, the shell event loop, frame render, and
terminal-emulator observation. It is not an app-only render measurement.

## Trace metrics

Target: `halbarad::latency`  
Level: `trace`  
Unit field: `duration_us`

| Metric | Start | End |
|---|---|---|
| `input_latency` | Submit key recognized | All outgoing input sends complete |
| `server_latency` | Server text/prompt event arrives | The resulting frame is flushed |
| `render_latency` | Dirty frame begins | The frame is flushed |

`render_latency` includes frame construction, optional resize, terminal writes,
and flush. It is a diagnostic breakdown; `server_latency` is the user-visible
end-to-end value.

```text
metric="input_latency" duration_us=... lines=... secret=...
metric="server_latency" duration_us=... event_kind="server_prompt"|"server_line"
metric="render_latency" duration_us=... rows=...
```

Capture manually with:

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

`server_latency` measures application handling through frame flush; it does not
include network RTT or the MUD's own processing time.

## Rules

- Emit instrumentation through `tracing` only.
- Guard clock reads with `tracing::enabled!(target: "halbarad::latency", TRACE)`.
- Use monotonic `Instant`.
- `server_latency` measures only user-visible server text/prompt events.
- Do not add per-phase metrics unless a concrete diagnosis needs them.
- Do not compare the synthetic PTY number directly with trace numbers; they
  measure different boundaries.
