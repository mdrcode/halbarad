# Performance Testing

**Status:** active
**Related:** `../plan/backlog.md`, `../plan/architecture.md`, `headless-harness.md`

## Purpose

Repeatable latency and overhead measurements for the interactive shell. UI
latency has two layers:

1. A PTY synthetic benchmark for `pty_keypress_to_render`.
2. Trace metrics from the automated fixture shell, or manually from a real MUD, for
   `shell_submit_to_send`, `shell_frame_render`, `shell_frame_build`,
   `shell_frame_write`, `shell_frame_flush`, and `shell_server_event_to_render`.

The runbook also runs the separate diagnostics writer, protocol-event overhead,
resize-replay/transcript-recording, and server-flood keypress tests.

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

Use `--debug` to select debug explicitly. The flood smoke is short by default;
`HALBARAD_TEST_PERF_SAMPLES` does not change its sample count.

## Synthetic benchmark

`tests/perf/pty.rs::measures_keypress_to_render_timing` is an ignored, manual PTY
benchmark. It measures keypress to composer render, with no server involvement.

```sh
cargo test --test perf measures_keypress_to_render_timing -- --ignored --nocapture
```

The synthetic and trace benchmarks default to 1,000 samples. Set
`HALBARAD_TEST_PERF_SAMPLES` to increase the sample count for more stable tail
percentiles:

```sh
HALBARAD_TEST_PERF_SAMPLES=30000 \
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
HALBARAD_TEST_PERF_FLOOD_RATES=10,100,1000 \
HALBARAD_TEST_PERF_FLOOD_SAMPLES=100 \
  cargo test --release --test perf measures_keypress_to_render_under_server_flood \
  -- --ignored --nocapture
```

This separate test floods the session with server lines at each rate in
`HALBARAD_TEST_PERF_FLOOD_RATES` (comma-separated lines/s, default `1000`) and
reports `pty_keypress_to_render_load_diagnostics_on_<rate>hz` and
`pty_keypress_to_render_load_diagnostics_off_<rate>hz`. It is not a
`halbarad::latency` trace metric.

The flood smoke defaults to 100 samples per mode. Set
`HALBARAD_TEST_PERF_FLOOD_SAMPLES` to change it. Large flood sample counts are
expensive in debug; use release for stable tails. Set
`HALBARAD_TEST_PERF_FLOOD_P99_BUDGET_US` to turn the report into a pass/fail check
against that p99 budget; when sweeping multiple rates, use a budget that is
valid for every rate or gate a single rate. The flood starts only after the
shell has rendered its first prompt, so startup backlog is not included.

## Resize replay benchmarks

Resize replay is measured against a counting terminal sink, so the numbers
isolate renderer wrapping, row allocation, transcript replay, and emitted
byte/write volume without PTY or terminal-emulator cost. Transcript storage
and retention live in `halbarad-transcript`; the harness commits typed
`TranscriptLine`s and passes the borrowed transcript to the renderer.

Production defaults retain up to 100,000 logical transcript lines and re-emit at
most the newest 5,000 logical transcript lines on a resize
(`lines_transcript_memory` and `lines_replay_resize`).
The benchmarks below explicitly set both the transcript retention limit and the
resize replay limit to the case's line count so they measure full replay
scaling rather than the production replay window. Logical lines are counted
before wrapping, so a narrow terminal can produce more wrapped rows than the
logical line count.

### Replay cost

```sh
HALBARAD_TEST_PERF_RESIZE_LINES=0,100,1000,10000,50000,100000 \
HALBARAD_TEST_PERF_RESIZE_STYLES=plain,ansi \
HALBARAD_TEST_PERF_RESIZE_SAMPLES=10 \
  cargo test --release --test perf measures_resize_replay \
  -- --ignored --nocapture
```

Defaults are lines `0,100,1000,10000,50000,100000`, styles `plain,ansi`, and
10 samples per case. Each output line reports `renderer_resize_replay` duration
percentiles, `retained_transcript_lines`, `resize_replay_lines`,
`replayed_transcript_lines`, `wrapped_rows`, emitted `output_bytes`,
`write_calls`, `allocations`, and `bytes_allocated` per replay at 80×24 and
120×40. The 50k/100k cases explicitly set the replay limit to the case line
count and keep retention at least the default 100,000 lines, so they are not
truncated by the production 100,000-line retention default or the 5,000-line
replay default; use release for those cases. `perf-testing.sh --debug` limits
the debug smoke to 10k lines.

To compare retention and replay windows independently, set
`HALBARAD_TEST_PERF_RESIZE_WINDOWS` to comma-separated `retained:replay` pairs;
it overrides `HALBARAD_TEST_PERF_RESIZE_LINES`:

```sh
HALBARAD_TEST_PERF_RESIZE_WINDOWS=10000:5000,5000:2000,5000:500 \
HALBARAD_TEST_PERF_RESIZE_STYLES=plain,ansi \
HALBARAD_TEST_PERF_RESIZE_SAMPLES=10 \
  cargo test --release --test perf measures_resize_replay \
  -- --ignored --nocapture
```

### Resize storm

```sh
cargo test --release --test perf measures_resize_storm -- --ignored --nocapture
```

Defaults: 60 events over a 1,000-line transcript with the replay limit set to
1,000 logical lines, alternating 80×24 and 120×40. It reports retained
transcript lines, the replay limit, total time, per-replay percentiles, replay
throughput, and per-replay output/allocation counts. This measures renderer
replay throughput under rapid successive resizes; it does not include event-loop
input handling or terminal delivery.

### Transcript recording

```sh
cargo test --release --test perf measures_transcript_push -- --ignored --nocapture
```

Measures moving 100,000 prebuilt typed `TranscriptLine`s into a
default-bounded transcript (100,000 logical lines) with line-count eviction, ID
binding, and timestamp assignment active; reports nanoseconds, alloc and
realloc call counts, and allocated bytes per line.

### Transcript retention truncation

```sh
HALBARAD_TEST_PERF_TRANSCRIPT_RETENTION_LINES=10000 \
HALBARAD_TEST_PERF_TRANSCRIPT_CHURN_LINES=100000 \
  cargo test --release --test perf measures_transcript_retention_truncation \
  -- --ignored --nocapture
```

Compares a prefilled transcript at its retention limit (every timed push evicts
the oldest line) against an otherwise identical transcript with enough capacity
to grow without eviction. Reports per-line nanoseconds, alloc and realloc call
counts, allocated bytes, and the eviction delta. The growing baseline includes
its own `VecDeque` growth reallocations, so read it as a practical comparison
rather than a pure microbenchmark of `pop_front`. Allocated bytes include the
positive growth delta from reallocations.

### Long-line stress

```sh
HALBARAD_TEST_PERF_RESIZE_STRESS_BYTES=262144 \
HALBARAD_TEST_PERF_RESIZE_STRESS_COLS=20 \
  cargo test --release --test perf measures_resize_long_line \
  -- --ignored --nocapture
```

The default stress case is a 256 KiB single line replayed at 20 columns. Set
`HALBARAD_TEST_PERF_RESIZE_STRESS_BYTES` to probe larger long-line replay cost.
The transcript retention budget is count-only, and normal shell ingestion
truncates lines over 10,000 bytes, but this harness feeds a transcript directly.
The replay limit counts logical lines, so one long logical line still replays
when `resize_replay_lines` is at least 1 but can expand into many wrapped rows;
do not run a very large case as a routine smoke without expecting a large row
expansion.

### Resize replay baseline

Measured 2026-12-22 with `./runbook/perf-testing.sh --release` on
`feat/logical-transcript-replay` after separating transcript retention and
resize replay limits. Replay cases explicitly set both limits to the case line
count and use `n=10`; storm uses 60 events over 1,000 lines. All timing columns
are microseconds for replay rows.

| Lines | Geometry | Plain p50 | Plain p99 | ANSI p50 | ANSI p99 |
|---:|---|---:|---:|---:|---:|
| 0 | 80×24 | 1 | 30 | 1 | 1 |
| 0 | 120×40 | 1 | 1 | 1 | 1 |
| 100 | 80×24 | 156 | 163 | 157 | 161 |
| 100 | 120×40 | 149 | 167 | 151 | 154 |
| 1,000 | 80×24 | 1569 | 1630 | 1575 | 1607 |
| 1,000 | 120×40 | 1496 | 1622 | 1514 | 1556 |
| 10,000 | 80×24 | 15781 | 15992 | 16191 | 16678 |
| 10,000 | 120×40 | 15120 | 15327 | 16149 | 17163 |
| 50,000 | 80×24 | 79824 | 98493 | 80438 | 82225 |
| 50,000 | 120×40 | 75868 | 76367 | 81100 | 84629 |
| 100,000 | 80×24 | 160677 | 167091 | 160979 | 161501 |
| 100,000 | 120×40 | 154576 | 164658 | 155518 | 164350 |

Storm (60 events × 1,000 lines, replay limit 1,000): total 93,912 µs, p50
1,563 µs, p99 1,737 µs, max 1,737 µs, 638.9 replays/s, 90,648 output bytes,
63 write calls, and 2,516 allocations per replay.

Earlier transcript push measurement (100,000 lines into the former
10,000-line default-bounded transcript, 10,000 retained): 23 ns/line, 0.00
allocations/line, 0.00 allocated bytes/line.
Long-line stress is manual and was not part of this full harness run.

The 10,000-line 80×24 case produces 20,000 wrapped rows, 930,026 output bytes,
914 `write_all` calls, 30,016 allocations, and 3,108,232 allocated bytes per
replay. The 100,000-line 80×24 case produces 200,000 wrapped rows, 9,300,016
output bytes, 9,095 `write_all` calls, 300,016 allocations, and 29,493,256
allocated bytes per replay.

Remaining allocations are dominated by `wrap_to_width` row strings; streaming
wrapping/writer reuse is the next optimization target. Do not gate on a timing
budget until a baseline is accepted.

### Retention/replay window comparison

Measured 2026-12-30 in release with
`HALBARAD_TEST_PERF_RESIZE_WINDOWS=10000:5000,5000:2000,5000:500`,
`plain,ansi`, and `n=10`. Timing columns are microseconds. Replay cost scales
with replayed logical lines; retained lines beyond the replay window do not
affect replay time.

| Retained | Replay | Geometry | Plain p50 | Plain p99 | ANSI p50 | ANSI p99 |
|---:|---:|---|---:|---:|---:|---:|
| 10,000 | 5,000 | 80×24 | 8004 | 10784 | 7976 | 8044 |
| 10,000 | 5,000 | 120×40 | 7541 | 7674 | 7709 | 7815 |
| 5,000 | 2,000 | 80×24 | 3161 | 3199 | 3177 | 3404 |
| 5,000 | 2,000 | 120×40 | 3022 | 3192 | 3060 | 3148 |
| 5,000 | 500 | 80×24 | 787 | 835 | 801 | 860 |
| 5,000 | 500 | 120×40 | 749 | 798 | 762 | 834 |

At 80×24 the 10k/5k, 5k/2k, and 5k/500 cases allocate 15,008, 6,008, and
1,508 times per replay respectively. The 10k/5k 80×24 case emits 465,021
output bytes over 459 `write_all` calls and 10,000 wrapped rows.

### End-to-end resize replay

`measures_resize_end_to_end` measures resize replay through a real PTY and a
terminal emulator, and joins the result with the frame trace split:

```sh
HALBARAD_TEST_PERF_RESIZE_SAMPLES=10 \
HALBARAD_TEST_PERF_RESIZE_WINDOWS=10000:5000,5000:2000,5000:500 \
  cargo test --release --test perf measures_resize_end_to_end \
  -- --ignored --nocapture
```

Defaults are the three windows above, styles are not involved, and each window
uses a fresh release binary in a termlens PTY with tracing enabled. The
benchmark streams `retention` short fixture lines, waits for the stream to go
idle, performs two warm-up resizes, then alternates 80×24 and 120×40 resizes.
`wall_p*_duration_us` covers `resize` through the matching completed DEC 2026
synchronized frame, including SIGWINCH, event-loop scheduling, frame work, PTY
writes, and terminal-emulator parsing; it excludes real GUI terminal
compositor paint. `render_p*_duration_us` is `shell_frame_render`,
`build_p50_duration_us` is non-I/O frame work, `write_p50_duration_us` is
cumulative surface `write_all`, `flush_p50_duration_us` is surface `flush`, and
`terminal_p*_duration_us` is `wall - render` (the tail after the app frame
finishes).

Measured 2026-12-30 in release with `n=10` per geometry. Timing columns are
microseconds. The fixture lines do not wrap at either geometry, so these build
timings are smaller than the counting-sink rows that use longer lines; compare
splits across windows rather than `build` against the counting-sink table.

| Retained | Replay | Geometry | Wall p50 | Wall p95 | Render p50 | Build p50 | Write p50 | Flush p50 | Terminal p50 |
|---:|---:|---|---:|---:|---:|---:|---:|---:|---:|
| 10,000 | 5,000 | 80×24 | 18923 | 19126 | 18691 | 3384 | 15301 | 0 | 231 |
| 10,000 | 5,000 | 120×40 | 21051 | 21980 | 20669 | 3384 | 17284 | 0 | 376 |
| 5,000 | 2,000 | 80×24 | 7952 | 8391 | 7687 | 1356 | 6249 | 80 | 256 |
| 5,000 | 2,000 | 120×40 | 8728 | 9009 | 8295 | 1341 | 6936 | 0 | 432 |
| 5,000 | 500 | 80×24 | 2073 | 2128 | 1735 | 352 | 1390 | 0 | 319 |
| 5,000 | 500 | 120×40 | 2409 | 2787 | 1959 | 348 | 1597 | 0 | 453 |

Most terminal-facing time appears inside `write_all` as PTY backpressure, not
after the app frame finishes: at 10k/5k 80×24, `write_all` takes 15,301 of the
18,691 µs render time, while the post-frame terminal tail is only 231 µs.
`flush` is negligible.

### Real-terminal resize trace

`measures_resize_replay` uses a counting terminal sink, so it excludes PTY and
terminal output cost. For a real-terminal measurement, run the release binary
with latency tracing enabled, populate a transcript, perform resizes, and read
the resulting `shell_frame_render` trace frames:

```sh
# Add to config.toml:
# [diagnostics]
# enabled = true
# directory = "/tmp/halbarad-resize-perf"
#
# In another shell: python3 runbook/local_fixture.py 4000
RUST_LOG="halbarad::latency=trace" ./target/release/halbarad 127.0.0.1:4000

# In the terminal: populate the transcript, for example with `stream 10000`
# against the local TCP fixture (10,000 short lines), or with long lines from a
# real MUD/fixture to exercise wrapping; wait for output to settle, then alternate:
#   80×24 -> 120×40 -> 80×24 -> 120×40 ...
# with ~400 ms between resizes, and quit.
```

Parse `metric="shell_frame_render"` frames from
`/tmp/halbarad-resize-perf/halbarad-diagnostics.log`. With a 10,000-line
transcript, ordinary stream and idle frames were below ~2.2 ms while resize
replay frames were substantially larger; the last N frames above ~5 ms
corresponded to the N resize events. Current builds also log
`shell_frame_build`, `shell_frame_write`, and `shell_frame_flush` for each
frame; `shell_frame_write` includes time blocked waiting for PTY/terminal
backpressure. These frame durations cover app-side frame construction, real PTY
writes, and flush; they do not include terminal emulator paint/reflow after
bytes are received.

Measured 2026-12-22 with release `170a3b7`, six measured frames per geometry
after two warm-up resizes:

| Target | 80×24 p50 (range) | 120×40 p50 (range) |
|---|---:|---:|
| tmux 3.8a, detached | 68.2 ms (50.0–71.1) | 67.2 ms (51.5–69.2) |
| Kitty 0.51.1, hidden | 44.8 ms (41.2–53.6) | 36.2 ms (30.7–47.6) |
| Kitty 0.51.1, visible window | 47.1 ms (39.5–51.9) | 42.0 ms (27.8–48.8) |
| iTerm2 3.7.10, visible window | 89.0 ms (85.1–89.7) | 66.0 ms (64.4–67.4) |

The tmux and hidden-Kitty rows use headless targets: tmux had no attached client
and Kitty used `--start-as=hidden`. The visible rows used an actual Kitty OS
window and a disposable iTerm2 window (AppleScript `create window with default
profile command ...`; iTerm2 updates `columns`/`rows` separately, so its table
uses the final frame of each pair, after both dimensions were applied).

The real-terminal timings are materially higher than the ~16 ms release sink
measurement for 10k lines because the application is writing the full replay
through a real PTY/terminal; visible GUI windows can add further backpressure/
rendering work. This trace was measured before the 5,000-line production resize
replay window; a 10,000-line transcript now replays only the newest 5,000
logical lines by default. The trace still measures app-side frame construction,
writes, and flush, not terminal paint/compositor work itself. The
counting-terminal benchmark remains the deterministic regression signal;
native measurements are manual target checks.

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
writes, and flush. Frame metrics end when the local frame is flushed, before
any connection resize notification. It is a diagnostic breakdown;
`shell_server_event_to_render` is the client-side end-to-end value.

`shell_frame_render` has three child duration metrics for the same frame:

- `shell_frame_build`: app-side frame work excluding renderer surface I/O
  (shell composition, title updates, wrapping, and buffer construction).
- `shell_frame_write`: cumulative renderer surface `write_all` time. This
  includes blocking on PTY or terminal backpressure.
- `shell_frame_flush`: cumulative renderer surface `flush` time.

`shell_frame_build + shell_frame_write + shell_frame_flush` is approximately
`shell_frame_render`. The split excludes terminal-emulator paint/reflow after
bytes are received.

Metric nesting:

- `shell_server_event_to_render` includes the `shell_frame_render` interval for
  the frame caused by that server event, plus preceding event handling and
  scheduling.
- `shell_frame_render` can occur without a server event, so its `n` is usually
  larger. Its `shell_frame_build`, `shell_frame_write`, and
  `shell_frame_flush` child metrics have the same `n`.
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
metric="shell_server_event_to_render" duration_us=... event_kind="prompt"|"line"
metric="shell_frame_render" duration_us=... rows=...
metric="shell_frame_build" duration_us=...
metric="shell_frame_write" duration_us=...
metric="shell_frame_flush" duration_us=...
```

`event_kind=prompt` is a live server prompt, and `line` is a completed server
line.

`tests/perf/pty.rs::measures_trace_latency` drives N commands through the echo
fixture (`line`) and N through the prompt fixture (`prompt`) with tracing
enabled and reports these metrics. Set `HALBARAD_TEST_PERF_SAMPLES` for N:

```sh
HALBARAD_TEST_PERF_SAMPLES=30000 \
  cargo test --release --test perf measures_trace_latency \
  -- --ignored --nocapture
```

The reported `n` is the actual sample count per metric; `shell_frame_render` and
`shell_submit_to_send` aggregate both fixtures, and `shell_frame_render` may also
fire for non-submit frames.

Record manually with:

```sh
# Add to config.toml:
# [diagnostics]
# enabled = true
# directory = "/tmp/halbarad-latency"
#
# In another shell: python3 runbook/local_fixture.py 4000
RUST_LOG="halbarad::latency=trace" ./target/debug/halbarad 127.0.0.1:4000
```

Play normally, then quit. The log is
`/tmp/halbarad-latency/halbarad-diagnostics.log`. The automated trace test parses the same
`metric`/`duration_us` fields.

For a real MUD, pass its endpoint:

```sh
# With the same [diagnostics] config:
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

Latest full harness run (2026-12-23, release; synthetic n=1000, flood n=100,
trace n=1000 submissions per fixture). All values are microseconds:

| Metric | n | p50 | p95 | p99 | max |
|---|---:|---:|---:|---:|---:|
| `pty_keypress_to_render` | 1000 | 183 | 260 | 408 | 658 |
| `pty_keypress_to_render_load_diagnostics_on_1000hz` | 100 | 255 | 773 | 1047 | 1434 |
| `pty_keypress_to_render_load_diagnostics_off_1000hz` | 100 | 197 | 376 | 402 | 480 |
| `shell_frame_render` | 7845 | 88 | 282 | 316 | 1506 |
| `shell_server_event_to_render:line` | 920 | 158 | 305 | 419 | 692 |
| `shell_server_event_to_render:prompt` | 993 | 77 | 169 | 207 | 424 |
| `shell_submit_to_send` | 2000 | 5 | 10 | 26 | 75 |

Earlier reference run (2026-12-13; `HALBARAD_TEST_PERF_SAMPLES=10000`; flood smoke at
100 samples, 1,000 lines/s):

| Metric | Debug n | Debug p50 | Debug p95 | Debug p99 | Debug max | Release n | Release p50 | Release p95 | Release p99 | Release max |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `pty_keypress_to_render` | 10000 | 2990 | 3102 | 3171 | 9202 | 10000 | 181 | 186 | 199 | 547 |
| `pty_keypress_to_render_load_diagnostics_on_1000hz` | 100 | 67216 | 418917 | 485626 | 635908 | 100 | 228 | 546 | 626 | 630 |
| `pty_keypress_to_render_load_diagnostics_off_1000hz` | 100 | 108943 | 391879 | 481605 | 598702 | 100 | 191 | 330 | 374 | 387 |
| `shell_frame_render` | 40006 | 1468 | 2999 | 3069 | 6020 | 40006 | 74 | 155 | 161 | 328 |
| `shell_server_event_to_render:raw_line` | 10000 | 2966 | 5764 | 5865 | 6380 | 10000 | 106 | 263 | 275 | 446 |
| `shell_submit_to_send` | 10000 | 1482 | 3004 | 3075 | 4126 | 10000 | 31 | 156 | 162 | 312 |

Latest diagnostics/protocol overhead (2026-12-23, release):

| Metric | Release |
|---|---:|
| diagnostics events | 50,000 |
| diagnostics enqueue | 8.15 ms (162 ns/event) |
| diagnostics drain | 196.81 ms |
| diagnostics total | 204.96 ms |
| diagnostics throughput | 243,953 events/s |
| `protocol_event_application` | 16 ns/event (1 alloc, 45 B) |
| `protocol_event_negotiation` | 0 ns/event (0 allocs, 0 B) |
| `protocol_event_subnegotiation` | 16 ns/event (1 alloc, 32 B) |
| `protocol_event_secret` | 0 ns/event (0 allocs, 0 B) |

Previous diagnostics/protocol overhead (2026-12-13):

| Metric | Debug | Release |
|---|---:|---:|
| diagnostics enqueue | 442 ns/event | 160 ns/event |
| diagnostics drain | 874.28 ms | 175.31 ms |
| diagnostics total | 896.43 ms | 183.34 ms |
| diagnostics throughput | 55,777 events/s | 272,725 events/s |
| `protocol_event_application` | 149 ns/event | 22 ns/event |
| `protocol_event_telnet_send` | 242 ns/event | 38 ns/event |
| `protocol_event_subnegotiation` | 146 ns/event | 24 ns/event |
| `protocol_event_secret` | 15 ns/event | 2 ns/event |

### Flood rate sweep

Latest full harness release flood (2026-12-23, 100 samples, 1,000 Hz). Values
are microseconds:

| Diagnostics | p50 | p95 | p99 | max |
|---|---:|---:|---:|---:|
| on | 255 | 773 | 1047 | 1434 |
| off | 197 | 376 | 402 | 480 |

Earlier rate sweep (2026-12-13; debug at 100 samples; release at 1,000 samples).
Values are microseconds:

| Profile | Rate | Diagnostics | p50 | p95 | p99 | max |
|---|---:|---|---:|---:|---:|---:|
| debug | 10 Hz | on | 3010 | 3864 | 5991 | 6133 |
| debug | 10 Hz | off | 2993 | 3196 | 5738 | 6171 |
| debug | 100 Hz | on | 3099 | 6201 | 7731 | 7771 |
| debug | 100 Hz | off | 3063 | 6235 | 7355 | 7689 |
| debug | 1000 Hz | on | 67879 | 297262 | 401595 | 464763 |
| debug | 1000 Hz | off | 76944 | 249025 | 293956 | 360904 |
| release | 10 Hz | on | 183 | 219 | 291 | 339 |
| release | 10 Hz | off | 183 | 194 | 208 | 350 |
| release | 100 Hz | on | 191 | 206 | 314 | 398 |
| release | 100 Hz | off | 191 | 208 | 321 | 444 |
| release | 1000 Hz | on | 198 | 386 | 434 | 468 |
| release | 1000 Hz | off | 197 | 375 | 392 | 670 |

The debug 1,000 Hz case shows keypress starvation: p50 ~67–109 ms and p99
~0.48 s, while 10/100 Hz stay near normal. Release stays sub-millisecond at p50
for all three rates. This is why large flood sample counts belong in release;
debug flood is a short stress smoke.

Use `HALBARAD_TEST_PERF_SAMPLES=10000` for a more stable p99 and `30000` for stable
tail percentiles of the synthetic and trace metrics. Do not compare values
across profiles.

## Rules

- Emit instrumentation through `tracing` only.
- Guard clock reads with `tracing::enabled!(target: "halbarad::latency", TRACE)`.
- Use monotonic `Instant`.
- `shell_server_event_to_render` measures only user-visible server text/prompt
  events.
- Do not add per-phase metrics unless a concrete diagnosis needs them.
- Do not compare the synthetic PTY number directly with trace numbers; they
  measure different boundaries.
