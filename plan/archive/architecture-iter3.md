# Architecture Review — Iteration 3

**Status:** complete; shell state and engine policy seams extracted  
**Baseline:** `a593af1`  
**Related:** `plan/archive/architecture-iter2.md`, `plan/backlog.md`

## Verdict

The crate graph is acyclic and the main seams are real:

- transport: `MudConnection` + `ConnectionEvent`
- engine: `MudEngine` + `EngineEvent` / `ShellAction`
- input: `Composer` + `ComposerView`
- rendering: `Terminal` + `DockContent` / `render_dock`
- diagnostics: app-owned tracing subscriber; engine/shell only emit

The risk is responsibility accretion, not broken layering.

## Current pressure points

| Type | Production lines | Problem |
|---|---:|---|
| `ShellState` | ~897 | Owns input, display, composition, formatting, help, stream, completion, and action routing. |
| `SessionEngine` | ~462 | Owns readiness, echo/secret policy, prompts, GMCP, keepalive, local commands, and transport status. |

**Post-iteration:** `ShellState` is now ~305 production lines and `SessionEngine`
~196. Prompt/secret policy, GMCP, and local commands are extracted; the table
above is the pre-split baseline.

## Target shape

```text
crates/halbarad-shell/src/
  state.rs              # ShellState: ownership, action routing, orchestration
  chrome.rs             # pure title/vitals/conditions/room/completion formatting
  submit.rs             # compound splitting and prompt echo planning
  state/input.rs        # InputState and input-only behavior
  state/display.rs      # DisplayState, compose, busy ticks, title refresh
```

Engine follow-up:

```text
crates/halbarad-engine/src/
  session.rs                 # SessionEngine orchestration
  session/prompt_policy.rs   # readiness, ECHO/SGA, secret, character mode
  session/gmcp_session.rs    # GMCP dispatch, state, keepalive
  commands.rs                # local command table and parsing
```

## Stages

1. **Pure chrome extraction** — move formatting helpers and their tests from
   `state.rs` into `chrome.rs`; move compound splitting and echo planning into
   `submit.rs`. No behavior change.
2. **State ownership split** — move `InputState` and `DisplayState` into
   `state/input.rs` and `state/display.rs`, then move their behavior.
3. **Engine policy split** — extract prompt/secret policy and GMCP dispatch from
   `SessionEngine` without changing `MudEngine`.

## Guardrails

- Do not split by line count alone; split by axis of change.
- Keep pure formatting functions testable without a terminal.
- No generic event bus or actor layer.
- No new crate unless a real independent consumer appears.
- Preserve existing `ShellAction` and `DockContent` behavior until their
  contracts are addressed separately.
