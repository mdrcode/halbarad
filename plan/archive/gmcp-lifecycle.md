# GMCP Lifecycle and Subscriptions

**Status:** archived; implemented (including connection hooks in B-101)
**Last updated:** 2026-12-22
**Related:** `plan/backlog.md` B-067, B-093, B-095, B-101,
`plan/archive/scripting-design-v1.md`, `plan/archive/session-lifecycle.md`,
`plan/archive/scripting-output-mutation.md`, `ecosystem/*.md`
**Crates:** `halbarad-script`, `halbarad-engine`, `halbarad-connection`,
`halbarad-supervisor`

## Goal

Make GMCP readiness and module subscriptions explicit lifecycle state:

- Readiness is a property of the current connection, with one edge-triggered
  transition path and a script query API.
- Scripts declare desired GMCP modules; the host owns those declarations by
  script generation and derives the effective support list.
- Wire state is simple: advertise the full effective list with
  `Core.Supports.Set` whenever subscriptions change or a VM is replaced on a
  live connection.
- Resolve the queued timer-while-disconnected question without a connection-
  gated pause/resume timer subsystem.

This subsumes:

- **B-067** GMCP support ownership
- **B-093** readiness and `gmcp.is_ready`
- **B-095** script timer behavior while disconnected

Explicitly out of scope:

- script connection open/close callbacks (implemented in B-101)
  (`connection.on_connect` / `connection.on_disconnect`)
- script unload and `on_unload`
- per-script teardown callbacks (deferred under B-068 until B-058 creates external
  cleanup needs)
- Lua global inspection/clearing (implemented separately in B-082)
- package management, per-script VMs, filesystem/network capabilities
- tracking server-advertised module capabilities
- auto-reconnect or reconnect policy

## First principles

GMCP has four distinct concerns:

1. **Connection lifecycle** — whether a transport session exists.
2. **Protocol readiness** — whether GMCP is negotiated on that connection.
3. **Desired subscriptions** — modules the client wants the server to send.
4. **Data cache** — the decoded `gmcp.*` table and raw payload map.

Desired subscriptions belong to the script host (baseline + script generations)
and survive a connection reset while the VM remains alive. The connection-scoped
data cache is cleared on unready and before ready callbacks. Wire subscription
state is not tracked as a per-module diff: the effective list is sent with one
full `Core.Supports.Set` whenever it changes while ready.

Readiness lives in `TelnetEngine`/`GmcpSession` for protocol state and in
`HostState.gmcp_ready` for script-visible state; both transition through the
existing `ConnectionEvent::GmcpReady`/`GmcpDisabled` path and explicit VM reset
helpers.

## Lifecycle model

```mermaid
stateDiagram-v2
  [*] --> Unready
  Unready --> Ready: GMCP negotiated (new connection epoch)
  Ready --> Unready: WONT GMCP / disconnect / EOF / reset
```

### Invariants

- `gmcp.is_ready()` is true exactly while the current connection has GMCP
  negotiated and the host has completed the ready transition.
- `Unready -> Ready` runs `on_ready` callbacks once per edge. Repeated
  `GmcpReady` while already ready is a no-op.
- `Ready -> Unready` clears cached data and sets readiness false; there is no
  `on_unready` callback API.
- On ready, clear the decoded object/raw cache before running `on_ready`
  callbacks.
- Deliver GMCP payloads only while ready. Payloads received while not ready are
  dropped rather than repopulating the cache.
- Desired script subscriptions survive a connection reset while the VM remains;
  the handshake or live `Core.Supports.Set` rebuilds the server side.
- Callback errors are logged/reported without preventing the state transition or
  later callbacks. Actions emitted before an error stand, as with other script
  callbacks.
- Callbacks and module desires are tagged with the current script generation and
  removed on reload or VM replacement. Generation `0` is reserved for host/config
  ownership.

## Desired subscriptions and ownership

Host-owned registry:

- **Host/config baseline:** initialized from `config.gmcp_modules` (default
  Core, Char, Room), preserving configured versions.
- **Script generation:** a module set per loaded script generation, mutated by
  `gmcp.register` and `gmcp.unregister`.

Effective desired modules are the union of baseline and all script generations.
Script operations affect only the current script generation's set:

- `gmcp.register(module)` is idempotent, allowed at load or runtime, and safe
  before ready.
- `gmcp.unregister(module)` removes only the current script generation's desire;
  baseline and other scripts keep the module.
- Modules must be non-empty, whitespace-free, and not reserved API keys.

Wire synchronization:

- At `GmcpReady`, the connection handshake must already carry the effective
  desired set. Supervisor obtains it from `ScriptedEngine::gmcp_modules()` before
  `connection.switch`. The host records that effective list as advertised and
  emits no redundant message.
- Whenever baseline or script desires change while ready, and the effective list
  differs from what was last advertised, emit one full
  `Core.Supports.Set ["<module> <version>", ...]` after the load/reload/callback
  boundary settles. A register+unregister flap with no net change emits nothing.
- Reloading a shared script replaces only that generation's desire; overlapping
  modules with other owners stay in the effective set.
- Failed reload discards the new generation's desires and restores the supports
  dirty flag; the old generation and advertised set remain intact.
- On unready/disconnect, clear advertised state and cache but keep desired sets
  for loaded scripts so the retained VM restores them on the next ready
  transition.
- Replacing a VM while connected (`/config` or `/reset`) preserves connection-
  owned readiness and raw cache, seeds the new VM's GMCP table from that cache,
  and — if the old connection was GMCP-ready — marks the new host ready, runs
  `on_ready`, and sends one full `Core.Supports.Set` for the new effective list.

Known boundary: `/gmcp <module> on|off` remains an immediate engine wire command
and is not persisted in the desired registry. It is a per-connection manual
override; reconnect restores configured baseline plus script desires.

## Script API

```lua
gmcp.register("Room")         -- declarative; safe before or after ready
gmcp.unregister("Room.Chars") -- removes this script generation's desire
gmcp.is_ready()               -- boolean for the current connection
gmcp.on_ready(function() ... end)
```

- `gmcp.on_ready` runs immediately when GMCP is already ready; otherwise it runs
  at the next ready edge.
- Callbacks run in registration order and are generation-owned.
- There is no `gmcp.on_unready`; scripts that pause work while disconnected use
  `gmcp.is_ready()` guards in their callbacks/timers.
- Scripts that call `gmcp.register` inside `gmcp.on_ready` still work; top-level
  registration is preferred so modules join the initial handshake.

Connection open/close callbacks are implemented in B-101 and follow
transport edges rather than GMCP readiness edges.

## Engine/supervisor plumbing

1. **Transition helpers** in `ScriptHost`:
   - `transition_gmcp_ready` / `transition_gmcp_unready` own readiness, cache
     clearing, and `on_ready` dispatch.
   - `ConnectionEvent::GmcpReady`/`GmcpDisabled` route through these helpers.
   - `ScriptedEngine::reset_connection` routes through the unready transition.
2. **Initial handshake supports**:
   - Supervisor queries `gmcp_modules()` before connecting/switching and passes
     effective supports to the connection handshake.
   - Config/profile scripts register at load time so they contribute to the
     initial handshake.
3. **Payload gating**:
   - Scripted host ignores `ConnectionEvent::Gmcp` while unready.
4. **VM replacement on a live connection**:
   - `ScriptedEngine::reset_vm()` snapshots connection-owned GMCP readiness/cache,
     builds a fresh host with the configured baseline, seeds cached values, and
     returns whether the old host was ready.
   - `activate_connected_gmcp()` marks the new host ready, runs ready
     callbacks, and emits one full `Core.Supports.Set` for the final effective
     list (including modules registered by those callbacks).
   - `halbarad-supervisor` uses this shared path for connected `/config` and
     `/reset`, and `ScriptedEngine` uses it for `/scripts reload-all`.

## B-095 timer behavior

Decision: **timers remain live while the script host exists**, including periods
with no active connection and disconnected states. This matches the majority
of ecosystem behavior (Mudlet, BlightMud, Powwow) and avoids a connection-gated
pause/resume state machine; TinTin++ stops timers only because its session and
timers are co-owned.

- `after`/`every` callbacks continue to run on engine ticks while disconnected.
- They run with `gmcp.is_ready() == false`; GMCP-aware scripts guard their
  callbacks with `gmcp.is_ready()` when they want quiet disconnected time.
  Connection-level hooks for non-GMCP scripts are implemented in B-101.
- `/connect` and `/disconnect` retain the VM and its timers. `/config` and
  `/scripts reload-all` replace the VM, and `/reset` clears it, dropping old
  timers while loading fresh scripts.

## Test plan

### Lifecycle transitions

- Ready once after `GmcpReady`; `on_ready` sees empty GMCP cache.
- Data arrives while ready populates `gmcp.*` and raw map.
- `GmcpDisabled` clears cache and subsequent payloads while unready do not
  repopulate it.
- Reconnect/new epoch: old data absent, effective desired supports present in
  handshake, and `on_ready` fires again.
- Callback errors in `on_ready` are reported, later callbacks still run, and
  transition state completes.
- VM replacement preserves GMCP cache/ready state across connected `/config`,
  `/reset`, and `/scripts reload-all`.

### Subscriptions

- Script registers before ready; module is in the effective handshake list; no
  duplicate Set after ready.
- Script registers while ready; one full `Supports.Set` emitted; duplicate
  register is idempotent.
- Register+unregister flap with no net change emits nothing.
- Unregistering a module another script or the baseline still owns changes
  nothing; removing the last owner emits a full Set without that module.
- Reload with overlapping modules emits no Set when the effective list is
  unchanged; new effective lists emit one full Set.
- Failed reload leaves the old generation and advertised set unchanged.
- `/gmcp` manual commands remain connection-local wire controls.

### Disconnect and timers

- Timers keep firing while disconnected with `gmcp.is_ready()` false.
- Connect/disconnect reconnect preserves timers and desired subscriptions; the
  VM is only replaced by `/config` or cleared by `/reset`.
- Diagnostics replay of `gmcp_ready` / `gmcp_disabled` follows the same
  transition behavior.

## Implementation notes

- The script host owns baseline specs, desired sets, and the last advertised
  spec list; the supervisor queries `ScriptedEngine::gmcp_modules()` for
  handshake/live synchronization.
- `/scripts reload-all`, connected `/config`, and `/reset` share VM replacement:
  fresh host, preserved connection GMCP cache/readiness, and one full
  `Core.Supports.Set`.
- Connection open/close script callbacks follow transport edges in B-101.
