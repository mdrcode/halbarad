# Performance Testing

**Status:** active
**Related:** `../plan/backlog.md`, `../plan/seams.md`, `headless-harness.md`

## Purpose

Repeatable latency and overhead measurements for the interactive shell. UI
latency has two layers:

1. A PTY synthetic benchmark for `pty_keypress_to_render`.
2. Trace metrics from the automated demo shell, or manually from a real MUD, for
   `shell_submit_to_send`, `shell_frame_render`, and
   `shell_server_event_to_render`.

The runbook also runs the separate diagnostics writer, protocol-event overhead,
and server-flood keypress tests.

## Quick run

```sh
./runbook/perf-testing.sh
```

Requires `cargo`. The script builds the selected profile and runs the synthetic,
diagnostics, protocol-event overhead, server-flood, and trace tests. It
defaults to debug.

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

The PTY benchmarks default to 1,000 samples. Set `HALBARAD_PERF_SAMPLES` to
increase the sample count for more stable tail percentiles:

```sh
HALBARAD_PERF_SAMPLES=30000 \
  cargo test --release --test perf measures_keypress_to_render_timing \
  -- --ignored --nocapture
```

It reports `pty_keypress_to_render` with `p50_duration_us`, `p95_duration_us`,
`p99_duration_us`, and `max_duration_us`. This includes PTY input delivery, the
shell event loop, frame render, and terminal-emulator observation. It is not an
app-only render measurement; compare numbers only within the same build profile.

Diagnostics journal writer throughput lives in `tests/perf/diagnostics.rs`:

```sh
cargo test --release --test perf measures_diagnostics_throughput -- --ignored --nocapture
```

Protocol event overhead:

```sh
cargo test --release --test perf measures_protocol_event_overhead -- --ignored --nocapture
```

Keypress latency under server flood:

```sh
HALBARAD_PERF_SAMPLES=30000 \
  cargo test --release --test perf measures_keypress_to_render_under_server_flood \
  -- --ignored --nocapture
```

This separate test floods the session with server lines every 1 ms and reports
`pty_keypress_to_render_load_diagnostics_on` and
`pty_keypress_to_render_load_diagnostics_off`. It is not a
`halbarad::latency` trace metric.

## Trace metrics

Target: `halbarad::latency`  
Level: `trace`  
Unit field: `duration_us`

| Metric | Start | End |
|---|---|---|
| `shell_submit_to_send` | Submit key recognized | All outgoing input sends complete |
| `shell_server_event_to_render` | Server text/prompt event arrives | The resulting frame is flushed |
| `shell_frame_render` | Dirty frame begins | The frame is flushed |

`shell_frame_render` includes frame construction, optional resize, terminal
writes, and flush. It is a diagnostic breakdown; `shell_server_event_to_render`
is the client-side end-to-end value.

Metric nesting:

- `shell_server_event_to_render` includes the `shell_frame_render` interval for
  the frame caused by that server event, plus preceding event handling and
  scheduling.
- `shell_frame_render` can occur without a server event, so its `n` is usually
  larger.
- `shell_submit_to_send` ends when outgoing sends complete. It does not include
  the following frame render or the later server response.
- The metrics are not additive.

```text
shell_submit_to_send:          [submit key] ───────────────► [sends complete]
shell_frame_render:                                            [dirty frame] ─► [flush]
shell_server_event_to_render:  [server event] ──────────────────────────────► [flush]
```

```text
metric="shell_submit_to_send" duration_us=... lines=... secret=...
metric="shell_server_event_to_render" duration_us=... event_kind="prompt"|"line"|"raw_line"
metric="shell_frame_render" duration_us=... rows=...
```

`event_kind=prompt` is a live server prompt, `line` is a completed server line,
and `raw_line` is the generic/demo connection line.

`tests/perf/pty.rs::measures_trace_latency` drives N commands through the shell
with tracing enabled and reports these metrics. Set `HALBARAD_PERF_SAMPLES` for
N:

```sh
HALBARAD_PERF_SAMPLES=30000 \
  cargo test --release --test perf measures_trace_latency \
  -- --ignored --nocapture
```

The reported `n` is the actual sample count per metric; `shell_frame_render`
may be larger than N because it also fires for non-submit frames.

Record manually with:

```sh
HALBARAD_STATE_DIR=/tmp/halbarad-latency \
RUST_LOG=halbarad::latency=trace \
./target/debug/halbarad
```

Play normally, then quit. The log is
`/tmp/halbarad-latency/halbarad.log`. The automated trace test parses the same
`metric`/`duration_us` fields.

For a real MUD, pass its endpoint:

```sh
HALBARAD_STATE_DIR=/tmp/halbarad-latency \
RUST_LOG=halbarad::latency=trace \
./target/debug/halbarad mud.example:4000
```

`shell_server_event_to_render` measures application handling through frame
flush; it does not include network RTT or the MUD's own processing time.

## Results table

Run both profiles, then record the results in one table. All values are
microseconds. Use one row per metric; append the event kind to
`shell_server_event_to_render`.

```sh
./runbook/perf-testing.sh --debug
./runbook/perf-testing.sh --release
```

Latest run (2026-12-13): debug at 100 samples, release at 1,000 samples:

| Metric | Debug n | Debug p50 | Debug p95 | Debug p99 | Debug max | Release n | Release p50 | Release p95 | Release p99 | Release max |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `pty_keypress_to_render` | 100 | 3049 | 3220 | 4496 | 4607 | 1000 | 181 | 211 | 343 | 531 |
| `pty_keypress_to_render_load_diagnostics_on` | 100 | 61992 | 298976 | 414043 | 506663 | 1000 | 199 | 395 | 484 | 672 |
| `pty_keypress_to_render_load_diagnostics_off` | 100 | 80042 | 296941 | 499282 | 722758 | 1000 | 196 | 384 | 433 | 691 |
| `shell_frame_render` | 406 | 1468 | 3022 | 3349 | 4009 | 4006 | 72 | 159 | 191 | 392 |
| `shell_server_event_to_render:raw_line` | 100 | 2717 | 5771 | 5805 | 6246 | 1000 | 109 | 248 | 297 | 739 |
| `shell_submit_to_send` | 100 | 1550 | 3009 | 3139 | 4472 | 1000 | 50 | 164 | 236 | 321 |

Latest diagnostics/protocol overhead (2026-12-13):

| Metric | Debug | Release |
|---|---:|---:|
| diagnostics enqueue | 438 ns/event | 164 ns/event |
| diagnostics drain | 885.79 ms | 182.60 ms |
| diagnostics total | 907.73 ms | 190.83 ms |
| diagnostics throughput | 55,082 events/s | 262,011 events/s |
| `protocol_event_application` | 151 ns/event | 23 ns/event |
| `protocol_event_telnet_send` | 243 ns/event | 38 ns/event |
| `protocol_event_subnegotiation` | 149 ns/event | 23 ns/event |
| `protocol_event_secret` | 15 ns/event | 2 ns/event |

The debug flood test is slow: 1,000 samples take roughly 10 minutes because
each sample waits for a render under a 1 ms server flood. This run used 100
debug samples to keep the pass under a minute; release used 1,000.

Use `HALBARAD_PERF_SAMPLES=10000` for a more stable p99 and `30000` for stable
tail percentiles of the PTY metrics. Do not compare values across profiles.

## Rules

- Emit instrumentation through `tracing` only.
- Guard clock reads with `tracing::enabled!(target: "halbarad::latency", TRACE)`.
- Use monotonic `Instant`.
- `shell_server_event_to_render` measures only user-visible server text/prompt
  events.
- Do not add per-phase metrics unless a concrete diagnosis needs them.
- Do not compare the synthetic PTY number directly with trace numbers; they
  measure different boundaries.
