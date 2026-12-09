# Latency Instrumentation

**Status:** implemented  
**Scope:** `halbarad-shell` only  
**Implementation:** `crates/halbarad-shell/src/latency.rs`

## Metrics

| Metric | Start | End |
|---|---|---|
| `input_latency` | Submit key recognized | All outgoing input sends complete |
| `server_latency` | Server text/prompt event arrives | The resulting frame is flushed |
| `render_latency` | Dirty frame begins | The frame is flushed |

`render_latency` includes frame construction, optional resize, terminal writes, and flush. It is a diagnostic breakdown; `server_latency` is the user-visible end-to-end value.

## Trace shape

Target: `halbarad::latency`  
Level: `trace`  
Unit field: `duration_us`

```text
metric="input_latency" duration_us=... lines=... secret=...
metric="server_latency" duration_us=... event_kind="server_prompt"|"server_line"
metric="render_latency" duration_us=... rows=...
```

Filter with:

```bash
RUST_LOG=halbarad::latency=trace
```

## Synthetic benchmark

`tests/tui_pty.rs::measures_keypress_to_render_timing` is an ignored, manual PTY
benchmark. It reports `keypress_to_render` with `p50_duration_us`,
`p95_duration_us`, `p99_duration_us`, and `max_duration_us`.

## Rules

- No custom log files or timing environment variables.
- Guard clock reads with `tracing::enabled!(target: "halbarad::latency", TRACE)`.
- Use monotonic `Instant`.
- `server_latency` measures only user-visible server text/prompt events.
- Do not add per-phase metrics unless a concrete diagnosis needs them.
