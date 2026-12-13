# Session Lifecycle: Connection, Engine, and Script Host

**Status:** target semantics; MR-03 and MR-04 pending
**Last updated:** 2026-12-13
**Related:** `plan/scripting-design-v1.md`, `plan/scripting-lifecycle.md`,
`plan/shell-variables.md`, `plan/backlog.md` MR-03/MR-04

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

Endpoint identity is **exact string equality**. There is no normalization:
`mume.org:4242`, `telnet://mume.org:4242`, and `127.0.0.1:4242` are different
endpoints. A user reconnecting to the same MUD under a different name gets a
new engine; that is intentional and documented.

## Lifecycle table

| Action | Connection | Engine / script host | Scripts |
|---|---|---|---|
| Startup | connect to configured endpoint | new | load `config.scripts` |
| `/connect` same endpoint | replace transport | keep | keep |
| `/connect` different endpoint | replace transport | **new, empty VM** | **none loaded** |
| `/config` while connected | keep | keep | reload `config.scripts` |
| `/config` while disconnected, same endpoint | reconnect transport | keep | reload `config.scripts` |
| `/config` while disconnected, different endpoint | new connection | new | load `config.scripts` |
| `/disconnect` | close | keep | keep |

Rules:

- `/connect` never loads scripts. It is a transport command.
- `/config` is the only runtime path that applies the config's `scripts = [...]`
  list. There are no hidden automatic scripts.
- Switching endpoints deliberately discards script state. Old-MUD globals,
  timers, and cached room/vitals state must not leak into a new MUD.
- Reconnecting to the same endpoint keeps the VM and scripts. Connection-scoped
  state is reset separately; see below.
- A `/load`ed script is not part of `config.scripts`. It survives same-endpoint
  reconnects and is lost on a different endpoint.

## Script command lifecycle

Script commands operate on the **current engine's** script host. They do not
create, replace, or reconnect transports.

| Command | Requires | Effect | Failure behavior |
|---|---|---|---|
| `/load <path>` | not loaded | loads a new script generation | no partial registrations |
| `/reload <path>` | loaded | replaces the script generation | old script remains active |
| `/unload <path>` | loaded | removes the script's registrations | nothing removed |
| `/scripts` | — | lists loaded canonical paths and counts | — |

Details:

- Script identity is the canonical path.
- `/load` does not silently reload; use `/reload`.
- `/reload` compiles and executes the new generation before removing the old
  one. A failed reload never leaves the user with no script.
- `/unload` removes triggers, aliases, timers, GMCP receive callbacks, and GMCP
  ready callbacks. It does not undo Lua globals, closures, or external side
  effects.
- `/scripts` is engine-scoped. It lists scripts loaded by config and by `/load`.
- GMCP registration is ready-gated: scripts call `gmcp.register` inside
  `gmcp.on_ready`. Pre-ready calls are script errors.
- `/unload` does not yet emit `Core.Supports.Remove` for modules registered by
  the script; see B-067.
- `/load` paths are absolute or relative to the client process working
  directory. Config `scripts` paths are relative to the config file.
- `/load`ed scripts are not part of `config.scripts`. They survive same-endpoint
  reconnects and are lost on a different endpoint.
- Config scripts are loaded at startup and by `/config`; `/connect` never loads
  them.
- No filesystem watcher, auto-reload, dependency reload, or package manager in
  v1.

Generation model:

- A script is one `.luau` file; package and module management are deferred.
- Every `/load` or `/reload` creates a new script generation.
- `/reload` compiles and executes the new generation before removing the old
  one. There is no event dispatch while loading, so old and new registrations do
  not interleave.
- Successful load/reload/unload changes emit lifecycle notices.
  `script_banner` adds an optional load/reload banner; a failed reload keeps the
  old banner.
- Failures are logged and surfaced as shell notices: `/load` leaves no partial
  registrations, `/reload` keeps the old script, `/unload` removes nothing.

Scope boundaries:

- Reload is transactional for registrations, not for arbitrary Lua globals,
  closures, or external side effects.
- Deferred: filesystem watcher, auto-reload, reload-all, dependency/package
  reload, per-script environments, stable user-facing names, and `/script`
  package namespace.

Verification owned by the scripting lifecycle plan:

- load twice -> error
- reload/unload unloaded path -> error
- unload removes triggers, aliases, timers, and GMCP callbacks
- reload replaces registrations without duplicate firing
- reload compile/runtime failure leaves the old script active
- reload resets timers from the old generation
- `/scripts` reports canonical paths and counts
- reconnect preserves loaded records; restart starts empty

See [scripting lifecycle](scripting-lifecycle.md) for the full generation and
failure model.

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

## Failure and edge cases

- A failed config parse keeps the active shell config and recreates the shell
  with it.
- A failed script load becomes a shell notice; a failed reload keeps the old
  script.
- `/config` while connected ignores the document's `endpoint`; it does not
  change the live connection.
- `/config` while disconnected may connect using the document's `endpoint`.
- If the config has no `scripts`, a new engine starts empty.
- Process restart is always a new engine and VM; no script state crosses.
- Cross-engine script state is not supported in v1.

## Current gaps

- **MR-03:** `/connect` and `/config` currently replace the engine on every
  endpoint switch. Same-endpoint reconnect must keep the engine.
- **MR-04:** the tick clock resets when the supervisor recreates the shell.
- **B-066/B-067/B-068:** unload/reload ownership and cleanup remain follow-ups.
