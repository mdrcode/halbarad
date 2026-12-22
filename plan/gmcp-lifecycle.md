# GMCP Lifecycle and Subscriptions

**Status:** implemented; B-101 connection hooks remain queued separately
**Last updated:** 2026-12-21
**Related:** `plan/backlog.md` B-067, B-093, B-095, B-101,
`plan/scripting-design-v1.md`, `plan/session-lifecycle.md`,
`plan/archive/scripting-output-mutation.md`, `ecosystem/*.md`
**Crates:** `halbarad-script`, `halbarad-engine`, `halbarad-connection`,
`halbarad-supervisor`

## Goal

Make GMCP readiness and module subscriptions explicit lifecycle state:

- Readiness is a property of the current connection, with one edge-triggered
  transition path and a clear script query/observation API.
- Scripts declare desired GMCP modules; the host owns those declarations by
  script generation and derives wire `Core.Supports.*` changes.
- Scripts can react when GMCP becomes ready or stops being ready.
- Resolve the queued timer-while-disconnected question using the same lifecycle
  model rather than adding independent timer policy.

This subsumes:

- **B-067** GMCP support ownership
- **B-093** GMCP-unready and ready-query hooks
- **B-095** script timer behavior while disconnected

Explicitly out of scope:

- **B-066** deleted-path unload/reload
- **B-068** `on_unload` / per-script teardown hook
- **B-082** Lua global inspection/clearing
- **B-101** connection open/close script callbacks (`connection.on_connect` /
  `connection.on_disconnect`), split out to the backlog
- package management, per-script VMs, filesystem/network capabilities
- tracking server-advertised module capabilities
- auto-reconnect or reconnect policy

## First principles

GMCP currently mixes five related but distinct things:

1. **Connection lifecycle** — whether a transport session exists (internal close
   and reset paths trigger GMCP unready; no script connection callback in this
   pass).
2. **Protocol readiness** — whether GMCP is negotiated on that connection.
3. **Desired subscriptions** — modules the client wants the server to send.
4. **Wire subscriptions** — `Core.Supports.*` messages actually sent on this
   connection.
5. **Data cache** — the decoded `gmcp.*` table and raw payload map.

Only connection readiness and the data cache are connection-scoped. Desired
subscriptions belong to the client/script host and survive connection reset
while the script VM remains alive. Wire subscriptions are rebuilt from desired
subscriptions when GMCP becomes ready. Callbacks and subscriptions belong to a
script generation and disappear on script unload/reload.

Current code keeps readiness in three places: telnet `remote_enabled`,
`GmcpSession.ready`, and `HostState.gmcp_ready`. Supervisor resets the engine
and host silently on disconnect; `GmcpDisabled` clears state without notifying
scripts; `gmcp.register` sends an immediate wire message only when ready and has
no ownership. The plan collapses transitions to one explicit path and separates
desire from wire state.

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
- `Ready -> Unready` and `Unready -> Ready` fire callbacks once per edge. A
  reset while already unready emits no `on_unready`; repeated `GmcpDisabled`
  does not emit duplicates.
- On ready and on unready, clear the decoded GMCP object and raw cache before
  running callbacks, matching the existing ready behavior. Callbacks always
  observe an empty data cache during a transition.
- Deliver GMCP payloads only while ready. Payloads received while not ready are
  dropped with a trace/warn rather than repopulating the cache.
- Desired script subscriptions survive a connection reset while the script VM
  remains; wire state is cleared on unready and rebuilt on ready.
- Connection close or reset (`/disconnect`, EOF, transport error, switch) while
  GMCP is ready emits `on_unready` once. Closing/resetting while unready emits
  no callback.
- Callback errors are logged/reported without preventing the state transition,
  later callbacks, or host cleanup. Actions emitted before an error stand, as
  with other script callbacks.
- Callbacks and module desires are tagged with the current script generation
  and removed on unload/reload. Generation `0` is reserved for host/config
  ownership and is never removed by script lifecycle operations.

## Desired subscriptions and ownership

Add a host-owned subscription registry with owners:

- **Host/config baseline:** initialized from `config.gmcp_modules` (default
  `Core`, `Char`, `Room`). It persists across script operations.
- **Script generation:** a module set per loaded script generation, mutated by
  `gmcp.register` and `gmcp.unregister`.

Effective desired modules are the union of all owners. Script operations affect
only the current script generation's set:

- `gmcp.register(module)` is allowed at any time, including before GMCP is
  ready. It adds the module to the current script generation's desired set and
  is idempotent.
- `gmcp.unregister(module)` removes the module from the current script
  generation's desired set only. It cannot remove a module still desired by the
  baseline or another script. It is idempotent and allowed while unready.
- Calling either from an unowned context (generation `0`) affects only the host
  owner.

Wire synchronization:

- Compute deltas between effective desired modules and the host's record of
  modules currently active on this connection.
- At `GmcpReady`, the connection handshake must already carry the effective
  desired set. Supervisor obtains it from the script host instead of passing
  only the static config list to `connection.switch`. Host records that wire set
  and emits no redundant Add for modules already covered.
- Register/unregister changes made while ready emit `Core.Supports.Add`/`Remove`
  for the net delta only, after the current load/reload/unload or callback
  boundary settles. Avoid Add/Remove flap if one callback registers and another
  unregisters.
- On unload/reload while ready, replace/remove the generation's desired set and
  emit only the net delta. Overlapping reloaded modules produce no wire
  traffic. Failed reload discards the new generation's desires and keeps the
  old generation's wire state.
- On unready/disconnect, forget the wire-active set but keep desired sets for
  loaded scripts so a prepared/reused engine restores them on the next ready
  transition.

Known boundary: `/gmcp <module> on|off` remains an immediate engine wire
command and is not persisted in the desired registry. It is a per-connection
manual override; reconnect restores configured baseline plus script desires.
Unifying manual `/gmcp` state is left for a follow-up if it causes friction.

## Script API

GMCP surface:

```lua
gmcp.register("Room")        -- declarative; safe before or after ready
gmcp.unregister("Room.Chars") -- removes this script generation's desire
gmcp.is_ready()              -- boolean for the current connection
gmcp.on_ready(function() ... end)
gmcp.on_unready(function() ... end)
```

- `gmcp.on_ready` keeps the existing convenience: if already ready, it runs
  immediately; otherwise it runs at the next ready edge.
- `gmcp.on_unready` never runs immediately for a script loaded while unready; it
  runs on the next ready -> unready edge.
- Callbacks run in registration order. `on_ready` and `on_unready` are
  generation-owned and removed with the script generation.
- Remove the current requirement that `gmcp.register`/`unregister` error unless
  ready. Existing scripts that call them inside `gmcp.on_ready` continue to work.

Connection open/close callbacks are not part of this pass; they are tracked as
B-101.

## Engine/supervisor plumbing

1. **Single transition helper** in the script host:
   - `transition_gmcp_ready` / `transition_gmcp_unready` own all state mutation,
     cache clearing, callback dispatch, and wire-delta emission.
   - `ConnectionEvent::GmcpReady`/`GmcpDisabled` continue through the existing
     connection event path into the same GMCP transition helper.
   - `ScriptedEngine::reset_connection` and supervisor close/reset paths route
     through the unready transition instead of silently toggling state; ensure a
     reset after an already-delivered `GmcpDisabled` is idempotent.
2. **Initial handshake supports**:
   - Supervisor queries the script engine for effective desired GMCP modules
     before `connection.switch`, and passes those to the connection handshake.
   - Configure/load order must be checked so config scripts loaded before connect
     contribute to the initial `Core.Supports.Set`. Scripts loaded after connect
     send net Add deltas when ready.
3. **Payload gating**:
   - Scripted engine/host ignores `ConnectionEvent::Gmcp` while unready (with a
     trace), keeping cache and callback semantics tied to a ready connection.

## B-095 timer behavior

Decision: **timers remain live while the script host exists**, including periods
with no active connection and prepared-engine states. This matches the majority
of ecosystem behavior (Mudlet, BlightMud, Powwow) and avoids a connection-gated
pause/resume state machine; TinTin++ stops timers only because its session and
timers are co-owned.

- `after`/`every` callbacks continue to run on engine ticks while disconnected.
- They run with `gmcp.is_ready() == false`; GMCP-aware scripts that want quiet
  time while disconnected use `gmcp.on_unready` to pause themselves or guard
  their callbacks. Connection-level hooks for non-GMCP scripts are B-101.
- When a discarded engine is replaced on a new `/connect` or `/config`, its
  timers disappear with the VM. A prepared failed-config engine reused by
  matching `/connect` retains its timers and desired GMCP subscriptions.
- Document this in `plan/session-lifecycle.md` and script docs; add regression
  tests rather than new timer APIs.

## Implementation slices

1. **Subscription registry and generation ownership**
   - Add host subscription storage (generation -> modules) and baseline module
     set; wire diff helper.
   - Make `gmcp.register`/`unregister` declarative and generation-owned; remove
     ready gating.
   - Integrate cleanup with existing `remove_script`/reload rollback.
2. **GMCP transition and script API**
   - Add `on_unready`, `is_ready`, unready callback storage, transition helper,
     payload gating, and cache-clear ordering.
   - Keep existing `on_ready` immediate behavior and callback error isolation.
3. **Handshake effective supports**
   - Pass effective baseline + script supports into connection switch/handshake;
     verify startup/config-script order and reconnect/reuse paths.
4. **Timer/disconnected resolution**
   - Add B-095 regression tests and documentation; no pause/resume subsystem.
5. **Docs/backlog**
   - Update `plan/scripting-design-v1.md` GMCP section, `plan/session-lifecycle.md`
     and script API docs; mark B-067/B-093/B-095 done once tested. B-101 remains
     queued for connection open/close callbacks.

## Test plan

### Lifecycle transitions

- Ready once after `GmcpReady`; `on_ready` sees empty GMCP cache.
- Data arrives while ready populates `gmcp.*` and raw map.
- `GmcpDisabled` clears cache, fires `on_unready` once, and subsequent payloads
  while unready do not repopulate cache.
- Reset/disconnect while ready fires `on_unready` once; reset after
  `GmcpDisabled` does not fire a duplicate.
- Reset/disconnect while unready fires no callback.
- Reconnect/new epoch: old data absent, effective desired supports present in
  handshake, and `on_ready` fires again.
- Callback errors in `on_ready`/`on_unready` are reported, later callbacks still
  run, and transition state completes.

### Subscriptions

- Script registers before ready; module is sent in the initial handshake; no
  duplicate Add after ready.
- Script registers while ready; Add emitted once; duplicate register is
  idempotent.
- Script unregisters a module another script or config baseline still owns; no
  Remove emitted; unregistering the last owner emits Remove once.
- Unload removes only modules no other owner wants; baseline survives.
- Reload with overlapping modules emits no Add/Remove flap; old-only modules
  Remove, new-only modules Add.
- Failed reload leaves old generation and wire set unchanged.
- `on_unready`/desired subscriptions survive connection reset for prepared
  engine reuse; discarded VM drops them.

### Disconnect and timers

- Timers keep firing while disconnected with `gmcp.is_ready()` false.
- Prepared engine reconnect preserves timers and desired subscriptions; new
  engine starts empty.
- Diagnostics replay of `gmcp_ready` / `gmcp_disabled` follows the same
  transition behavior.

## Implementation notes

- The script host owns desired and wire-active GMCP sets; the supervisor queries
  the engine for effective supports before `connection.switch`.
- Module names must be non-empty and whitespace-free; no reserved-module
  special-casing beyond existing GMCP API key protection.
- `/gmcp` manual commands remain connection-local wire controls; script
  unload/reload diffs only remove modules no baseline or other script owns.
- Connection open/close script callbacks are deferred to B-101.
