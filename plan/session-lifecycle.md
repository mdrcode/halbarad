# Session and Script Lifecycle

**Status:** implemented; open follow-ups are B-066/B-068 and connection hooks
B-101
**Last updated:** 2026-12-21
**Related:** `plan/scripting-design-v1.md`, `plan/archive/shell-variables.md`,
`plan/archive/persistent-shell.md`, `plan/backlog.md` B-065/B-066/B-067/B-068/B-101

## Goal

Give the connection, engine, script host, and loaded scripts explicit
lifecycles. The connection is the transport; the engine and script host are the
MUD instance; scripts are code units loaded into that instance.

## Ownership

- The app supervisor owns the connection, engine, and shell lifecycle.
- `/connect` owns **transport only** and is available only while disconnected.
- `/config <path>` owns **configuration and script loading** while disconnected;
  bare `/config` only reports the currently loaded config.
- The shell owns presentation and terminal lifecycle; replacing the engine must
  not rewind engine time or clear the visible screen.
- `ShellConfig` (dock, keys, bindings) is app-level and survives engine
  replacement. Lua globals, triggers, aliases, timers, and GMCP callbacks live
  in the script host and do not.

## Endpoint identity

Endpoint identity is **exact string equality**. There is no normalization for
identity: `mume.org:4242`, `telnet://mume.org:4242`, and `127.0.0.1:4242` are
different endpoints. The dialer strips a `telnet://` prefix and surrounding
whitespace only at the connection boundary. A user reconnecting to the same MUD
under a different name gets a new engine; reconnecting after `/disconnect` also
starts a fresh engine.

## Connection / engine / script-host lifecycle

| Action | Connection | Engine / script host | Scripts |
|---|---|---|---|
| Startup | connect to configured endpoint | new | load `config.scripts` |
| `/config` (bare) | unchanged | unchanged | unchanged; reports loaded config path |
| `/connect` while connected (any target) | reject | keep | keep |
| `/config <path>` while connected | reject | keep | keep |
| `/connect` to prepared config endpoint while disconnected | connect | reuse prepared engine | keep prepared `config.scripts` |
| `/connect` to any other endpoint while disconnected | connect | **new, empty VM** | **none loaded** |
| `/config <path>` while disconnected | connect if configured | new | load `config.scripts` |
| `/disconnect` | close | reset connection state | keep until next `/connect` or `/config`, then discarded |

Rules:

- `/connect` never loads scripts. It is a transport command.
- `/connect` and `/config <path>` are rejected while connected with
  `already connected to <endpoint>; disconnect first` and leave the transport,
  engine, scripts, and shell unchanged.
- A bare `/connect` reports the usage line when disconnected.
- Bare `/config` reports `Config: <path>` or `no config loaded`; it never
  reloads, reconnects, loads scripts, or resets the session.
- `/config <path>` is the only runtime path that applies the config's
  `scripts = [...]` list. There are no hidden automatic scripts.
- `/disconnect` ends the session: a subsequent `/connect` starts a fresh engine
  and empty VM rather than retaining the previous engine/scripts.
- A prepared config endpoint is the exception: if `/config <path>` loaded
  scripts and then failed to connect, `/connect <configured endpoint>` reuses
  that prepared engine and its loaded scripts.
- Switching endpoints deliberately discards script state. Old-MUD globals,
  timers, and cached room/vitals state must not leak into a new MUD.
- A `/load`ed script is not part of `config.scripts`. It survives while the
  session remains connected, and is lost on `/disconnect` followed by
  `/connect`, or on any new `/config <path>`.

## Script model

v1 has one code-unit concept: **script**.

- A script is one `.luau` file, identified by its canonical path.
- A script may register multiple triggers, aliases, timers, and GMCP callbacks.
- **Package** is a distribution concept, not a second name for a loaded script.
  Package management and manifests are deferred.
- **Module** is deferred until Halbarad has `require`, imports, and exports.

```mermaid
stateDiagram-v2
  [*] --> Loaded: /load
  Loaded --> Loaded: /reload success
  Loaded --> Loaded: /reload failure (old stays)
  Loaded --> [*]: /unload
```

## Script commands

```text
/load <path>      load a new script; error if already loaded
/reload <path>    replace a loaded script; error if not loaded
/unload <path>    remove a loaded script; error if not loaded
/scripts          list loaded scripts and registration counts
```

| Command | Requires | Effect | Failure behavior |
|---|---|---|---|
| `/load <path>` | not loaded | loads a new script generation | no partial registrations |
| `/reload <path>` | loaded | replaces the script generation | old script remains active |
| `/unload <path>` | loaded | removes the script's registrations | nothing removed |
| `/scripts` | — | lists loaded canonical paths and counts | — |

Example:

```text
/scripts
/Users/mdr/code/halbarad/mume/scripts/combat.luau  triggers=0 aliases=0 timers=0 gmcp=1 gmcp_ready=1

/reload mume/scripts/combat.luau
/unload mume/scripts/combat.luau
```

Script identity is the canonical path. `/load` stays explicit; it does not
silently reload an existing path. `/load` paths are absolute or relative to the
client process working directory. Config `scripts` paths are relative to the
config file.

Successful lifecycle changes emit notices:

```text
Loaded: mume/scripts/combat.luau [combat transition detector]
Reloaded: mume/scripts/combat.luau [combat transition detector]
Unloaded: mume/scripts/combat.luau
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
next_script_generation: u64,
```

### Load

1. Canonicalize the path.
2. Reject if the path is already loaded.
3. Read and compile the source.
4. Execute under a new generation.
5. On failure, truncate any registrations created by the attempt and leave
   existing scripts untouched.
6. On success, record the canonical path and generation.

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

### Unload

1. Canonicalize the path; require it to be loaded.
2. Remove the generation's triggers, aliases, timers, GMCP receive callbacks,
   and GMCP ready callbacks.
3. Remove the loaded record.

Unload does **not** undo globals set by the script, closures still referenced by
other scripts, or external side effects. The VM remains alive. True isolation
would require per-script environments and is deferred.

## Script-owned registrations

Every registration needs an owner:

- triggers
- aliases
- timers (`after`, `every`)
- GMCP receive callbacks
- GMCP ready and unready callbacks
- desired GMCP module subscriptions (`gmcp.register` / `gmcp.unregister`)

`echo`, `send`, and `send_gmcp` are actions, not registrations; they do not need
ownership. `/load`-time actions emitted by a script are forwarded normally.
Config-script load-time `send` is not: it is ignored with a notice. Config
scripts should send from a trigger, timer, or other runtime callback.

`gmcp.register` / `gmcp.unregister` are declarative and generation-owned, so
scripts may call them at load or runtime. The host unions the config baseline
with all script desires and emits net `Core.Supports.Add`/`Remove` changes.
`gmcp.on_ready` still runs immediately if GMCP is already ready, and
`gmcp.on_unready` observes the opposite edge.

## Disconnect reset

Disconnecting resets connection-scoped state while the retained engine waits
for shutdown or replacement:

- `TelnetEngine`: readiness, ECHO/SGA, secret/character mode, GMCP lifecycle,
  keepalive deadline, module, MSDP/MSSP, and last option.
- `ScriptHost`: GMCP data/raw, wire-active subscriptions, and `gmcp_ready =
  false` reset; unready callbacks run once. Loaded scripts, triggers, aliases,
  timers, callbacks, and desired GMCP subscriptions remain until the engine is
  replaced.
- The next `/connect` or `/config <path>` installs a new engine, so retained
  scripts and callbacks are not attached to the new connection.

## Persistent shell

- One shell instance lives for the supervisor run; see
  [`persistent-shell.md`](archive/persistent-shell.md).
- `/config <path>` while disconnected applies shell configuration in place
  before loading scripts and attempting its configured endpoint.
- Successful `/connect` and `/disconnect` call `reset_session` and
  `context_changed`; bare `/config` does neither.
- The visible screen is preserved; existing rows are treated as history and
  scroll into native scrollback instead of being overwritten.
- The engine tick clock is owned by the engine lifetime; installing a prepared
  engine does not rewind script timers.

## Failure and logging

- `/load` failure: log path and error; no registrations.
- `/reload` compile failure: log; old script stays.
- `/reload` execution failure: log; new registrations discarded; old stays.
- `/unload` failure: log; nothing removed.
- A failed config parse keeps the active shell config, engine, and scripts.
- A failed script load becomes a shell notice; a failed reload keeps the old
  script.
- Status messages remain user-facing; tracing remains the diagnostic record.

## Config reconciliation

- Bare `/config` only reports the loaded path (`Config: <path>`) or
  `no config loaded`.
- `/config <path>` is accepted only while disconnected. It applies the new
  shell config, installs a fresh engine, loads `config.scripts` from scratch,
  and connects if the document has an `endpoint`.
- Removing a script from `config.scripts` does **not** automatically unload it
  in the current engine; use `/unload` explicitly.
- `/reload <path>` reloads an individual script without changing config or
  reconnecting.
- `/connect` never loads config scripts. After connecting, use `/load`; to
  apply a config file's scripts, `/disconnect` first and then run
  `/config <path>`.
- A failed `/config <path>` endpoint connect keeps the config and prepared
  scripts installed; `/connect <configured endpoint>` reuses them.

## Testing / verification

Connection and shell:

- bare `/config` reports the loaded path without reloading or resetting
- `/connect` and `/config <path>` while connected are rejected with
  `already connected to <endpoint>; disconnect first`
- `/disconnect` followed by same-endpoint `/connect` starts an empty VM
- `/config <path>` while disconnected installs a fresh engine, loads scripts,
  and connects to its configured endpoint
- a prepared config engine is reused only by `/connect <configured endpoint>`
- the persistent shell preserves the visible screen and transcript
- installing a prepared engine does not rewind the engine tick clock

Script lifecycle:

- GMCP readiness emits ready/unready hooks once per edge and clears cached GMCP
  data before callbacks
- script GMCP modules are generation-owned; unload/reload emits only net
  `Core.Supports` changes and handshake includes effective desired modules
- payloads received while GMCP is not ready are ignored
- timers continue while the VM exists with `gmcp.is_ready() == false`
- load twice -> error
- reload unloaded path -> error
- unload unloaded path -> error
- unload removes triggers, aliases, timers, and GMCP callbacks
- reload replaces registrations without duplicate firing
- reload compile failure leaves the old script active
- reload runtime failure leaves the old script active
- reload resets timers from the old generation
- `/scripts` reports canonical paths and counts
- relative and absolute paths resolve consistently
- disconnect followed by reconnect starts empty; prepared engine retry retains
  the config-loaded scripts

## Open issues

- B-066: `/unload` should resolve a loaded script by its stored canonical path
  so it works after deletion or move; `/reload` still requires readable source.
- B-068: there is no `on_unload` hook for script cleanup.
- B-101: connection open/close callbacks (`connection.is_connected`,
  `on_connect`, `on_disconnect`) remain queued separately from GMCP readiness.

## Accepted limitations

- Reload is transactional for registrations, not for arbitrary Lua globals,
  closures, or external side effects.
- Script identity is the canonical path; there are no stable names yet.
- There is no filesystem watcher or automatic reload.
- Removing a script from `config.scripts` does not unload it.
- Endpoint identity is raw string equality; only the dialer strips `telnet://` and
  surrounding whitespace at connect time.
- Cross-engine script state is not supported in v1.
- Process restart is always a new engine and VM; no script state crosses.
- Script timers remain live while the VM exists, including disconnected and
  prepared-engine states; `gmcp.is_ready()` is false without a ready connection
  and GMCP scripts can pause via `gmcp.on_unready`.
- Connection-level open/close script callbacks are deferred to B-101.

## Deferred

- filesystem watcher / auto-reload
- reload-all
- dependency/package reload
- per-script environments
- stable user-facing script names instead of paths
- `/script` package namespace
- package management and capability model (B-058)

## Implementation order

1. Add script records and generation ownership.
2. Add `/scripts`.
3. Add `/unload`.
4. Add `/reload`.
5. Add command help/completion and tests.
6. Done: same-endpoint engine preservation and connection reset (MR-03).
7. Done: engine tick clock monotonic across shell recreation (MR-04).
