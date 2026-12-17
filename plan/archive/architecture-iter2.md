# Architecture Review — Iteration 2

**Status:** all review items resolved; AR-1, AR-4, AR-5, and AR-6 implemented, AR-2/AR-3 closed as documentation/boundary decisions
**Baseline:** `c8a1bdf`  
**Last updated:** 2026-12-08  
**Related:** `plan/architecture.md`, `plan/backlog.md`, `plan/archive/architecture-iter1.md`,
`plan/archive/gmcp-dock.md`

## Verdict

The current architecture is **not monkey spaghetti**. The crate graph is acyclic,
state is local, the engine is synchronous, and transport/renderer/input have real
boundaries.

The debt is concentrated in two places:

1. Mirrored GMCP state plus an expanding action enum.
2. Engine ownership of transport vocabulary.

Neither required a rewrite. Both are now resolved: GMCP state is snapshotted, and
the engine/transport boundary is named explicitly instead of abstracted
speculatively.

## Current topology

```mermaid
flowchart LR
  Input[halbarad-input] --> Renderer[halbarad-renderer]
  Input --> Shell[halbarad-shell]
  Renderer --> Shell
  Conn[halbarad-connection] --> Engine[halbarad-engine]
  Conn --> Shell
  Engine --> Shell
  Shell --> App[halbarad binary/lib]
```

The shell is the composition root. It is allowed to know connection, engine,
input, and renderer. Lower crates must not reach upward.

## What is clean

- No dependency cycles.
- Transport is isolated in `halbarad-connection`: socket, Telnet codec, MCCP,
  GMCP framing, and adapter.
- Renderer does not know the engine or connection.
- Engine is synchronous and testable: no async, terminal, or socket.
- Tests exist at the useful seams: protocol units, engine state, renderer, and PTY.

Do not replace these boundaries with a generic event bus or actor layer. The
problems are local contracts, not missing indirection.

## Smells and recommendations

### AR-1. Mirror GMCP state and action RPC — implemented

**Status:** implemented. `GmcpState` owns the engine-side GMCP fields; the shell
receives one `GmcpView` snapshot; `WONT GMCP` resets the aggregate in one
assignment.

The engine owns GMCP state:

- `CharName`
- `CharVitals`
- `CharStatusVars`
- `RoomChars`
- `Group`
- `Conditions`
- Comm channel metadata and enablements

The shell mirrors a subset:

- `char_name`
- `vitals`
- `conditions`
- `room_chars`

Every feature requires parallel edits across:

- engine state,
- a `ShellAction` variant,
- a shell match arm,
- a shell state field,
- dock composition/formatting.

Symptoms:

- `WONT GMCP` emits four empty snapshots plus a status.
- `Comm.Channel.Text` is parsed, delivered, then discarded by the shell.
- `Char.StatusVars` is stored but has no consumer.
- Empty vitals need a render guard to avoid a styled blank line.

This is the main accretion path.

**Target:** introduce a `GmcpState` aggregate in the engine and expose one
read-only snapshot/view to the shell. Reset becomes `GmcpState::default()`, not a
manually maintained field list.

Preferred shape:

```rust
struct GmcpState {
    char_name, vitals, status_vars,
    room_chars, group, conditions,
    comm_channels, comm_enabled,
}
```

Then either:

- one `ShellAction::Gmcp(GmcpView)`, or
- `MudEngine::gmcp_view()` read by the shell at compose time.

Keep `Comm.Channel.Text` as a separate event stream; it is not HUD state and will
belong to a future chat surface.

**Acceptance:**

- One authoritative GMCP state.
- Disable/reset is a single `Default` assignment.
- Existing display actions are reduced or removed.
- Shell has no per-field GMCP reset logic.
- Comm text remains independent and unwritten to the transcript.

### AR-2. Engine is not transport-independent — done

`halbarad-engine` imports `ConnectionEvent`, `Prompt`, `PromptLine`,
`TelnetOption`, and `CharacterEncoding`. It handles ECHO/SGA, prompt detection,
charset, GMCP, and Telnet subnegotiation.

The crate, `SessionEngine`, `MudEngine`, `EngineEvent`, and `ConnectionEvent`
now name this boundary explicitly: the engine is a Telnet session engine, and
`MudEngine` is a synchronous event/action port rather than a transport
abstraction. A second transport is documented as the trigger for
protocol-neutral events or a shared vocabulary crate.

**Acceptance:**

- The boundary is named accurately in docs and traits.
- A second transport is the trigger for neutralization, not speculation.

### AR-3. `SessionEngine` is becoming a god object — done

`SessionEngine` owns transport policy, prompt/secret behavior, GMCP state,
channel enablement, keepalive, and local commands. The file is large partly
because of inline tests.

**Target:** extract `GmcpState` first (AR-1). Consider a local-command table later.
Do not split the whole engine without a second reason.

**Resolution:** AR-1 moved GMCP state into `GmcpState`; AR-4 moved local commands
into `commands.rs`; iteration 3 extracted `session/prompt_policy.rs` and
`session/gmcp_session.rs`. `SessionEngine` is now an orchestration layer at
roughly 196 production lines. No further split is planned until a second engine
consumer or transport lands.

### AR-4. Duplicate command and package vocabulary — done

GMCP package names and versions now live in `halbarad_connection::telnet::gmcp`
as `Package` constants and `DEFAULT_PACKAGES`; `Registry::default` derives the
handshake from them. `halbarad_engine::gmcp::GMCP_MODULES` owns the parser
mapping and references the same package constants, with a coverage test that
fails if the two lists drift.

Local commands now live in `halbarad_engine::commands::LOCAL_COMMANDS`.
`SessionEngine` dispatches from `LocalCommand::parse`, shell completions derive
from `local_command_names`, and both default and application help derive from
`local_command_help`. The prompt-echo usage status uses the same table.

### AR-5. UI knows Telnet types — done

`StatusEvent::Telnet` now carries a display label (`String`) instead of a
`TelnetOption`. The engine formats the option name, including `OPTION(n)` for
unknown options, and the shell formats only the label and byte count.

### AR-6. Dock contract overload — done

`DockContent` now separates row reservation from content:

```rust
reserve_status2: bool,
status2: &str,
```

`DockOrder` validates that an order contains exactly one `Input` slot at
construction. `render_dock` accepts only `&DockOrder`, so the invariant is
enforced by the type rather than a debug assertion; invalid orders return
`DockOrderError` from `DockOrder::new`. `ShellConfig::dock_order` stores the
validated type.

## Execution order

The review is closed. AR-1, AR-4, AR-5, and AR-6 are implemented. AR-2/AR-3
were closed as documentation/boundary decisions; no further code change is
planned until a second transport or another engine responsibility lands.

## Non-goals

- No big-bang crate rewrite.
- No generic event bus.
- No actor extraction without a second consumer.
- No transport abstraction without a second transport.
- No UI redesign while doing AR-1.

## Verification

Current baseline: `cargo test --workspace` — 214 tests; fmt, clippy, and deny
clean. Each follow-up must keep the full suite green and add focused tests at the
touched seam.
