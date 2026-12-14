# Session and Script Lifecycle

**Status:** implemented; MR-10 native terminal verification pending
**Last updated:** 2026-12-13
**Related:** `plan/scripting-design-v1.md`, `plan/shell-variables.md`,
`plan/backlog.md` MR-03/MR-04/MR-10, B-065/B-066/B-067/B-068

## Goal

Give the connection, engine, script host, and loaded scripts explicit
lifecycles. The connection is the transport; the engine and script host are the
MUD instance; scripts are code units loaded into that instance.

## Ownership

- The app supervisor owns the connection, engine, and shell lifecycle.
- `/connect` owns **transport only**.
- `/config` owns **configuration and script loading**.
- The shell owns presentation and terminal lifecycle; recreating the shell must
  not rewind engine time or clear the visible screen.
- `ShellConfig` (dock, keys, bindings) is app-level and survives engine
  replacement. Lua globals, triggers, aliases, timers, and GMCP callbacks live
  in the script host and do not.

## Endpoint identity

Endpoint identity is **exact string equality**. There is no normalization for
identity: `mume.org:4242`, `telnet://mume.org:4242`, and `127.0.0.1:4242` are
different endpoints. The dialer strips a `telnet://` prefix and surrounding
whitespace only at the connection boundary. A user reconnecting to the same MUD
under a different name gets a new engine; that is intentional and documented.

## Connection / engine / script-host lifecycle

| Action | Connection | Engine / script host | Scripts |
|---|---|---|---|
| Startup | connect to configured endpoint | new | load `config.scripts` |
| `/connect` same endpoint while connected | unchanged | keep | keep |
| `/connect` same endpoint while disconnected | connect | keep | keep |
| `/connect` different endpoint | replace transport | **new, empty VM** | **none loaded** |
| `/config` while connected | keep | keep | reload `config.scripts` |
| `/config` while disconnected, same endpoint | reconnect transport | keep | reload `config.scripts` |
| `/config` while disconnected, different endpoint | new connection | new | load `config.scripts` |
| `/disconnect` | close | keep | keep |

Rules:

- `/connect` never loads scripts. It is a transport command.
- A same-endpoint `/connect` while connected emits
  `already connected to <endpoint>` and leaves the transport, engine, and
  scripts unchanged. Disconnect first to reconnect.
- A bare `/connect` reports the current connection in the transcript when
  connected, or the usage line when disconnected.
- `/config` is the only runtime path that applies the config's `scripts = [...]`
  list. There are no hidden automatic scripts.
- Switching endpoints deliberately discards script state. Old-MUD globals,
  timers, and cached room/vitals state must not leak into a new MUD.
- Reconnecting to the same endpoint keeps the VM and scripts. Connection-scoped
  state is reset separately; see below.
- A `/load`ed script is not part of `config.scripts`. It survives same-endpoint
  reconnects and is lost on a different endpoint.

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
1. /Users/mdr/code/halbarad/mume_dev/scripts/tea.luau
   triggers=0 aliases=1 timers=1 gmcp=0

/reload mume_dev/scripts/tea.luau
/unload mume_dev/scripts/tea.luau
```

Script identity is the canonical path. `/load` stays explicit; it does not
silently reload an existing path. `/load` paths are absolute or relative to the
client process working directory. Config `scripts` paths are relative to the
config file.

Successful lifecycle changes emit notices:

```text
Loaded: mume_dev/scripts/tea.luau [Type `tea` to start a cup]
Reloaded: mume_dev/scripts/tea.luau [Type `tea` to start a cup]
Unloaded: mume_dev/scripts/tea.luau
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
    trigger_ids: Vec<u64>,
    alias_ids: Vec<u64>,
    timer_ids: Vec<u64>,
    gmcp_callback_ids: Vec<u64>,
    gmcp_ready_callback_ids: Vec<u64>,
}
```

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
- GMCP ready callbacks

`echo`, `send`, and `send_gmcp` are actions, not registrations; they do not need
ownership. `/load`-time actions emitted by a script are forwarded normally.
Config-script load-time `send` is not: it is ignored with a notice. Config
scripts should send from a trigger, timer, or other runtime callback.

`gmcp.register` / `gmcp.unregister` are ready-time actions, not load-time
actions. Scripts call them inside `gmcp.on_ready`; calling them before GMCP is
ready is a script error. `gmcp.on_ready` runs immediately if GMCP is already
ready, so `/load` during a session still registers modules.

## Same-endpoint reconnect reset

Keeping the engine does not mean keeping transport state. On a same-endpoint
reconnect, reset connection-scoped state while preserving scripts and callbacks:

- `SessionEngine`: readiness, ECHO/SGA, secret/character mode, GMCP lifecycle,
  keepalive deadline, package, MSDP/MSSP, and last option.
- `ScriptHost`: GMCP data/raw and `gmcp_ready = false`; preserve loaded scripts,
  triggers, aliases, timers, and GMCP callbacks.
- The new connection emits `GmcpReady`; `gmcp.on_ready` callbacks rerun and
  re-register modules.

Scripts that cache connection-specific state should clear it in
`gmcp.on_ready`.

## Shell recreation

- Shell recreation happens for `/config`, `/connect`, and `/disconnect`.
- The visible screen is preserved; existing rows are treated as history and
  scroll into native scrollback instead of being overwritten. MR-06 implements
  this.
- The engine tick clock is owned by the engine lifetime, not the shell. Shell
  recreation must not rewind timers or GMCP keepalive. MR-04 covers this.

## Failure and logging

- `/load` failure: log path and error; no registrations.
- `/reload` compile failure: log; old script stays.
- `/reload` execution failure: log; new registrations discarded; old stays.
- `/unload` failure: log; nothing removed.
- A failed config parse keeps the active shell config and recreates the shell
  with it.
- A failed script load becomes a shell notice; a failed reload keeps the old
  script.
- Status messages remain user-facing; tracing remains the diagnostic record.

## Config reconciliation

- `/config` loads new `config.scripts` entries and reloads existing ones.
- Removing a script from `config.scripts` does **not** automatically unload it.
  Use `/unload` explicitly.
- `/load`ed scripts are not part of `config.scripts` and are untouched by
  `/config` unless the same path is listed there.
- `/connect` never loads config scripts. After a different-endpoint connect, run
  `/config` or `/load` to populate the new VM.
- `/config` while connected ignores the document's `endpoint`; it does not
  change the live connection.
- `/config` while disconnected may connect using the document's `endpoint`.

## Testing / verification

Connection and shell:

- same-endpoint `/connect` keeps loaded scripts and registrations
- different-endpoint `/connect` starts an empty VM
- `/config` while connected keeps the connection and reloads scripts
- `/config` while disconnected reconnects according to endpoint identity
- shell recreation preserves the visible screen
- shell recreation does not rewind the engine tick clock

Script lifecycle:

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
- reconnect preserves loaded records; restart starts empty

## Open issues

- B-066: `/reload` and `/unload` canonicalize the path before lookup, so a
  deleted or moved file cannot be reloaded/unloaded by its old path.
- B-067: `gmcp.register` / `gmcp.unregister` are actions, not owned
  registrations; unloading a script does not automatically send
  `Core.Supports.Remove`.
- B-068: there is no `on_unload` hook for script cleanup.
- MR-03: same-endpoint reconnect must keep the engine; `/connect` must remain
  transport-only.
- MR-04: shell recreation must not rewind the engine tick clock.

## Accepted limitations

- Reload is transactional for registrations, not for arbitrary Lua globals,
  closures, or external side effects.
- Script identity is the canonical path; there are no stable names yet.
- There is no filesystem watcher or automatic reload.
- Removing a script from `config.scripts` does not unload it.
- Endpoint aliases create a new engine; no normalization is performed.
- Cross-engine script state is not supported in v1.
- Process restart is always a new engine and VM; no script state crosses.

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
