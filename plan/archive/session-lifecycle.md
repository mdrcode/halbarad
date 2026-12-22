# Session and Script Lifecycle

**Status:** archived; implemented; no open v1 issues (B-068 deferred behind B-058)
**Last updated:** 2026-12-22
**Related:** `plan/archive/scripting-design-v1.md`, `plan/archive/gmcp-lifecycle.md`,
`plan/archive/shell-variables.md`, `plan/archive/persistent-shell.md`,
`plan/backlog.md` B-065/B-067/B-068/B-093/B-101

## Goal

Give the connection, engine, script host, and loaded scripts explicit
lifecycles. The connection is the transport; the engine and script host are the
MUD instance; scripts are code units loaded into that instance.

## Ownership

- The app supervisor owns the connection, engine, and shell lifecycle.
- `/connect` owns **transport only** and is available only while disconnected.
  It never creates, replaces, or clears the VM.
- `/disconnect` closes transport and resets connection-scoped state only; it
  never creates, replaces, or clears the VM.
- `/config <path>` owns configuration and profile script loading. Bare `/config`
  reports the currently loaded config path.
- `/scripts` owns loaded script operations (`load`, `reload`, `reload-all`).
- `/reset` owns script VM replacement only.
- The shell owns presentation and terminal lifecycle; replacing the script VM
  must not rewind engine time or clear the visible screen.
- `ShellConfig` (dock, keys, bindings) is app-level and survives engine
  replacement. Lua globals, triggers, aliases, timers, and GMCP callbacks live
  in the script host and do not.

## Config/script boundary

Config application happens only on startup or `/config <path>`. A script reload
(`/scripts reload`, `/scripts reload-all`) and `/reset` never re-read or
reprocess config. The config's script list is the only config-owned input to
script lifecycle; other config values (shell layout, endpoint, baseline GMCP
modules, script root) are applied when the engine/VM is installed or used only
for presentation.

Scripts must not depend on config-derived state that would need reprocessing
on reload. If a future setting affects script execution, expose it as explicit
host/runtime state rather than a config value that a reload must chase.

## Endpoint identity

Endpoint identity is **exact string equality**. There is no normalization for
identity: `mume.org:4242`, `telnet://mume.org:4242`, and `127.0.0.1:4242` are
different endpoints. The dialer strips a `telnet://` prefix and surrounding
whitespace only at the connection boundary. Endpoint changes affect transport
and endpoint context; they do not reset the script VM or profile.

## Connection / engine / script-host lifecycle

| Action | Connection | Engine / script host | Scripts |
|---|---|---|---|
| Startup | connect to configured endpoint | new | load `config.scripts` |
| `/config` (bare) | unchanged | unchanged | unchanged; reports loaded config path |
| `/connect` while connected (any target) | reject | keep | keep |
| `/config <path>` while connected | keep | fresh script VM | apply shell config; load `config.scripts`; ignore endpoint with notice |
| `/scripts load/reload/reload-all` | unchanged | same wrapped engine; reload-all replaces VM | load/reload/rebuild current set |
| `/reset` | unchanged | fresh empty script VM | none |
| `/connect` while disconnected | connect | keep engine; reset connection state | keep VM and scripts |
| `/config <path>` while disconnected | connect if configured | new | load `config.scripts` |
| `/disconnect` | close | reset connection state | keep VM and scripts |
| Server EOF / transport loss | close | reset connection state; stay disconnected | keep VM and scripts |

Rules:

- `/connect` never loads scripts. It is a transport command that reuses the
  current VM.
- `/connect` and `/disconnect` while connected behave as before; `/connect`
  while connected is rejected with `already connected to <endpoint>; disconnect
  first`.
- Bare `/connect` reports the usage line when disconnected.
- Bare `/config` reports `Config: <path>` or `no config loaded`; it never
  reloads, reconnects, loads scripts, or resets the session.
- `/config <path>` is the runtime path that applies a config's `scripts =
  [...]` list. It always starts a fresh script VM. While connected it preserves
  the current transport, session endpoint, history, and context, applies shell
  configuration, and ignores a differing config endpoint with a notice.
- `/disconnect` closes transport and resets connection-scoped state, but does
  not discard the VM; a subsequent `/connect` reuses it, including scripts,
  globals, timers, and desired GMCP modules.
- Server EOF/transport loss returns to the disconnected shell with a notice
  instead of exiting; the VM remains available for `/connect`.
- Switching endpoints preserves the current profile/scripts/state. Users who
  want a clean environment or different profile explicitly use `/reset` or
  `/config <path>`.
- A `/scripts load`ed script is not part of `config.scripts`. It survives while
  the VM remains, participates in `/scripts reload-all`, and is lost on `/reset`
  or any `/config <path>`.

## Script model

v1 has one code-unit concept: **script**.

- A script is one `.luau` file, identified by its canonical path.
- A script may register multiple triggers, aliases, timers, and GMCP callbacks.
- **Package** is a distribution concept, not a second name for a loaded script.
  Package management and manifests are deferred.
- **Module** is deferred until Halbarad has `require`, imports, and exports.

There is no per-script unload. A script can be replaced (`reload`), the loaded
set can be rebuilt (`reload-all`), or the whole VM can be cleared (`reset`).
Per-script unload would only remove host registrations while leaving shared Lua
globals and closures behind, so it is intentionally not part of the command
surface.

```mermaid
stateDiagram-v2
  [*] --> Loaded: /scripts load
  Loaded --> Loaded: /scripts reload success
  Loaded --> Loaded: /scripts reload failure (old stays)
  Loaded --> Rebuilt: /scripts reload-all
  Rebuilt --> Loaded: current set reloaded in order
  Loaded --> [*]: /reset or /config fresh VM
```

## Script commands

```text
/scripts                    list loaded scripts and registration counts
/scripts load <path>        load a new script; error if already loaded
/scripts reload <path>      replace a loaded script; error if not loaded
/scripts reload-all         fresh VM, then reload the currently loaded set in order
/reset                      fresh empty VM (scripts and Lua state cleared)
```

| Command | Requires | Effect | Failure behavior |
|---|---|---|---|
| `/scripts load <path>` | not loaded | loads a new script generation | no partial registrations |
| `/scripts reload <path>` | loaded | replaces the script generation | old script remains active |
| `/scripts reload-all` | — | rebuilds a fresh VM and reloads the current loaded set in load order | per-script errors are notices; surviving scripts load |
| `/reset` | — | replaces the VM with an empty one | reports reset failure |
| `/scripts` | — | lists loaded canonical paths and counts | — |

Example:

```text
/scripts
/Users/mdr/code/halbarad/mume/scripts/combat.luau  triggers=0 aliases=0 timers=0 gmcp=1 gmcp_ready=1

/scripts reload mume/scripts/combat.luau
/scripts reload-all
```

Script identity is the canonical path. `/scripts load` stays explicit; it does
not silently reload an existing path. `/scripts load` paths are absolute or
relative to the client process working directory. Config `scripts` paths are
relative to the config file. `/scripts reload-all` snapshots the canonical paths
in original load order before rebuilding the VM.

Successful lifecycle changes emit notices:

```text
Loaded: mume/scripts/combat.luau [combat transition detector]
Reloaded: mume/scripts/combat.luau [combat transition detector]
Reset: script VM cleared
```

`script_banner` sets the optional bracketed text. It is trimmed, must be a
single line, and the last call wins. A failed reload keeps the previous banner.

## Generation model

Rules, timers, and callbacks are owned by a script generation, not just by a
path. A reload creates a new generation; the old generation is removed only
after the new one succeeds.

```rust
struct ScriptRecord {
    path: PathBuf,
    script_generation: u64,
    banner: Option<String>,
}
```

Each registered trigger, alias, timer, GMCP callback, and GMCP ready callback
carries its owning `script_generation`; the record does not keep ID lists.

`ScriptHost` owns:

```rust
loaded: HashMap<PathBuf, ScriptRecord>,
load_order: Vec<PathBuf>,
next_script_generation: u64,
```

### Load

1. Canonicalize the path.
2. Reject if the path is already loaded.
3. Read and compile the source.
4. Execute under a new generation.
5. On failure, truncate any registrations created by the attempt and leave
   existing scripts untouched.
6. On success, record the canonical path and generation in load order.

### Reload

1. Canonicalize the path; require it to be loaded.
2. Read and compile the new source. A compile failure leaves the old script
   untouched.
3. Execute the new source under a **new generation**.
4. If execution fails, discard the new generation's registrations; the old
   generation remains active.
5. On success, remove the old generation's registrations and replace the record.

Old and new registrations briefly coexist during step 3, but the host does not
dispatch events while loading, so there is no interleaving. A failed reload
never leaves the user with no script.

### Reload-all

1. Snapshot loaded canonical paths in load order.
2. Replace the VM with a fresh host, preserving connection-owned GMCP readiness
   and raw cache.
3. Load each snapshotted script in order into the new host; a missing or failed
   script produces an error notice while later scripts still attempt to load.
4. If the connection had GMCP ready, mark the new host ready and send one full
   `Core.Supports.Set` with the effective module list plus any ready callbacks.

### Reset

`/reset` replaces the VM with an empty host:

- clears all loaded scripts, Lua globals, triggers, aliases, timers, callbacks,
  and script-desired GMCP modules;
- preserves the wrapped engine, connection, session endpoint, shell config,
  context, history, and loaded config path;
- preserves connection-owned GMCP readiness/cache so new scripts can observe
  the still-live GMCP state;
- if connected with GMCP ready, marks the new VM ready and sends one full
  `Core.Supports.Set` with only the baseline modules.

## Script-owned registrations

Every registration needs an owner:

- triggers
- aliases
- timers (`after`, `every`)
- GMCP receive callbacks
- GMCP ready callbacks
- connection connect and disconnect callbacks (`connection.on_connect` / `connection.on_disconnect`)
- desired GMCP module subscriptions (`gmcp.register` / `gmcp.unregister`)

`echo`, `send`, and `send_gmcp` are actions, not registrations; they do not need
ownership. Script load-time actions emitted by a script are forwarded normally.
Config-script load-time `send` is ignored with a notice; config scripts should
send from a trigger, timer, or other runtime callback.

`gmcp.register` / `gmcp.unregister` are declarative and generation-owned, so
scripts may call them at load or runtime. The host unions the config baseline
with all script desires and advertises the effective list with a full
`Core.Supports.Set` whenever it changes. `gmcp.on_ready` still runs immediately
if GMCP is already ready; `gmcp.is_ready()` queries readiness. GMCP payloads are
ignored while not ready, and cached data is cleared before ready callbacks.

## Disconnect reset

Disconnecting resets connection-scoped state while the retained engine waits
for shutdown or replacement:

- `TelnetEngine`: readiness, ECHO/SGA, secret/character mode, GMCP lifecycle,
  keepalive deadline, module, MSDP/MSSP, and last option.
- `ScriptHost`: GMCP data/raw and `gmcp_ready = false` reset; desired GMCP
  subscriptions, loaded scripts, triggers, aliases, timers, and callbacks remain
  until the engine is replaced or the VM is rebuilt.
- The next `/connect` reuses the retained VM; desired GMCP subscriptions and
  scripts remain and the connection handshake advertises effective modules.
  `/config <path>` and `/reset` replace or clear the VM explicitly.

## Persistent shell

- One shell instance lives for the supervisor run; see
  [`persistent-shell.md`](persistent-shell.md).
- `/config <path>` applies shell configuration in place; connected config does
  not call `reset_session` or change context.
- Successful `/connect` and `/disconnect` call `reset_session` and
  `context_changed`; bare `/config` does neither.
- The visible screen is preserved; existing rows are treated as history and
  scroll into native scrollback instead of being overwritten.
- The engine tick clock is owned by the engine lifetime; connect/disconnect do
  not rewind script timers. `/config <path>` while disconnected establishes a
  fresh engine and clock.

## Failure and logging

- `/scripts load` failure: log path and error; no registrations.
- `/scripts reload` compile/execution failure: log; old script stays.
- `/scripts reload-all` script failure: error notice; remaining snapshot scripts
  still load in order.
- `/reset` failure: error notice; no partial state change.
- A failed config parse keeps the active shell config, engine, and scripts.
- A failed script load becomes a shell notice; a failed reload keeps the old
  script.
- Status messages remain user-facing; tracing remains the diagnostic record.

## Config reconciliation

- Bare `/config` only reports the loaded path (`Config: <path>`) or
  `no config loaded`.
- `/config <path>` while disconnected applies shell config, installs a fresh
  engine, loads `config.scripts`, and connects if the document has an
  `endpoint`.
- `/config <path>` while connected validates the config first, then applies
  shell config and a fresh script VM in place, loads `config.scripts`, keeps the
  live connection, and ignores a differing config endpoint with a notice.
- Removing a script from `config.scripts` takes effect on the next `/config`
  (fresh VM); there is no unload command.
- `/scripts reload` reloads an individual script without changing config or
  reconnecting.
- `/scripts reload-all` reloads the currently loaded set, including ad-hoc
  scripts, without changing config.
- `/reset` clears the current VM without loading config scripts or changing the
  recorded config path.
- A failed `/config <path>` endpoint connect keeps the config, VM, and scripts
  installed; `/connect <any endpoint>` reuses that VM.

## Testing / verification

Connection and shell:

- bare `/config` reports the loaded path without reloading or resetting
- `/connect` while connected is rejected
- `/config <path>` while connected applies shell config/scripts, keeps the
  connection, and notices an ignored endpoint
- connected `/config` sends one full `Core.Supports.Set` with effective modules
- `/disconnect` followed by `/connect` keeps VM/scripts and resets connection
  state, timers, and GMCP readiness
- server EOF keeps the shell alive disconnected and preserves VM/scripts for
  `/connect`
- `/config <path>` while disconnected installs a fresh engine, loads scripts,
  and connects to its configured endpoint
- failed `/config` endpoint connect retains VM/scripts for `/connect`
- `/reset` clears scripts without disconnecting
- the persistent shell preserves the visible screen and transcript
- connect/disconnect do not rewind the engine tick clock

Script lifecycle:

- GMCP readiness clears cached data and runs `on_ready` once per edge; payloads
  while unready are ignored
- script GMCP modules are generation-owned; changes send one full
  `Core.Supports.Set` and handshake includes effective desired modules
- VM replacement preserves connection GMCP cache/ready and sends baseline or
  effective supports
- timers continue while the VM exists with `gmcp.is_ready() == false`
- load twice -> error
- reload unloaded path -> error
- reload replaces registrations without duplicate firing
- reload compile/runtime failure leaves the old script active
- reload resets timers from the old generation
- `/scripts reload-all` rebuilds the current loaded set in original order and
  includes ad-hoc scripts
- `/scripts` reports canonical paths and counts
- relative and absolute paths resolve consistently
- disconnect/reconnect and server-drop reconnect retain the VM and scripts
- connection hooks fire once per transport edge with GMCP reset before
  `on_disconnect` and immediate `on_connect` for scripts registered while connected

## Open issues

- None for v1. B-068 (optional script teardown hook for reload/reset cleanup;
  no unload hook) is deferred behind B-058.

## Accepted limitations

- Reload/reset are transactional for registrations, not for arbitrary Lua
  globals, closures, or external side effects.
- Script identity is the canonical path; there are no stable names yet.
- There is no filesystem watcher or automatic reload.
- No per-script unload; use `/scripts reload-all`, `/reset`, or `/config`.
- Endpoint identity is raw string equality; only the dialer strips `telnet://` and
  surrounding whitespace at connect time.
- Cross-engine script state is not supported in v1.
- Process restart is always a new engine and VM; no script state crosses.
- Script timers remain live while the VM exists, including disconnected and
  connection-loss states; `gmcp.is_ready()` is false without a ready connection.
- Connect/disconnect do not reset or replace the VM; use `/reset` or `/config`
  to clear or replace scripts and profile state.
- Connection hooks run on transport edges, not GMCP readiness edges; they are
  generation-owned and do not fire on `/quit`.

## Deferred

- filesystem watcher / auto-reload
- dependency/package reload
- per-script environments
- stable user-facing script names instead of paths
- `/script` package namespace
- package management and capability model (B-058)

## Implementation status

1. Done: script records and generation ownership.
2. Done: `/scripts` listing and subcommands (`load`, `reload`, `reload-all`).
3. Done: `/reset` VM replacement and connected `/config` VM replacement.
4. Done: full `Core.Supports.Set` GMCP synchronization on VM/subscription changes.
5. Done: command help/completion and tests.
6. Done: same-endpoint engine preservation and connection reset (MR-03).
7. Done: engine tick clock monotonic across shell recreation (MR-04).
