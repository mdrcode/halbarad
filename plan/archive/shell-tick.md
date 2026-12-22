# Shell Tick

**Status:** archived; accepted for v1; revisit only if measurements justify it
**Last updated:** 2026-12-22
**Related:** `plan/archive/shell-variables.md`, `plan/archive/session-lifecycle.md`,
`plan/backlog.md` B-070

## Decision

The app event loop drives the engine and shell on a fixed **25 ms** tick:

```rust
interval(Duration::from_millis(25))
```

Script timers and shell-variable refreshes are quantized to this tick. That is
acceptable for v1.

## What the tick drives

- `EngineEvent::Tick(elapsed_ms)`
- Lua `after` / `every` timers
- GMCP keepalive checks
- busy-prompt animation (8 ticks = 200 ms per frame)
- shell-variable polling

It does **not** imply a render. The shell renders only when `dirty` is set.
The ticker lives in `crates/halbarad-supervisor/src/event_loop.rs`; `halbarad-shell` has no engine
dependency after B-083.

## Why 25 ms

- 40 Hz is responsive for shell data.
- Script timers get 25 ms resolution.
- Idle cost is one engine tick every 25 ms.
- Input and connection events are event-driven, not tick-driven.
- Busy animation only needs 200 ms frames.
- GMCP keepalive only needs 60 s checks.

No benchmark currently justifies a different value.

## External references

- **BlightMud**: `timer.on_tick` every 100 ms; individual timers scheduled by
  the `timer` crate at their own deadlines; network poll timeout 10 ms.
- **Mudlet**: event-driven Qt timers; `tempTimer` accepts fractional seconds.
- **MUSHclient**: timer intervals in seconds; no fixed client-wide 40 Hz tick.
- **TinTin++**: event loop around socket/input readiness; scheduled tickers.

There is no industry-standard shell tick to match. BlightMud is the closest Rust
reference and uses a coarser generic tick with per-timer scheduling.

## Accepted consequences

- Script timers are quantized to 25 ms.
- A global changed by a server-event callback is visible to bindings on the next
  tick.
- No sub-tick binding refresh.
- Idle shells still call `engine.apply(Tick)` 40 times per second.

## Revisit triggers

- scripts need finer than 25 ms timer accuracy
- timer callback load makes a fixed tick expensive
- shell-variable polling becomes a measurable cost
- idle CPU becomes material
- a deadline scheduler becomes worthwhile

## Future option

Replace the fixed tick with a next-deadline scheduler:

```text
next wake = min(
    next script timer,
    next busy-animation frame,
    next GMCP keepalive,
    next shell-variable poll,
)
```

This preserves timer accuracy without waking 40 times per second when nothing
is due. It is deferred.
