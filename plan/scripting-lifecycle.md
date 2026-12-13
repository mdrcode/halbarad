# Scripting Lifecycle

**Status:** B-065 implemented
**Last updated:** 2026-12-12
**Implementation:** `crates/halbarad-script`
**Related:** `plan/scripting-design-v1.md`, `plan/session-lifecycle.md`,
`plan/scripting-ecosystem-compat.md`, `plan/backlog.md` B-065

## Goal

Give loaded scripts an explicit lifecycle:

```text
absent -> loaded -> loaded -> absent
           load      reload   unload
```

The lifecycle is manual. There is no filesystem watcher, auto-reload, or
dependency reload in this slice.

## Terminology decision

**Script** is the only code-unit term.

**Package** is a distribution concept, not a second name for the loaded code
unit. A package may contain one script (a single file) or several scripts (a
directory). Package management and manifests are deferred.

**Module** is deferred until Halbarad has `require`, imports, and exports. Do
not use it for a side-effectful v1 script.

## Terminology

v1 has **one** code-unit concept: **script**.

- A script is one `.luau` file, identified by its canonical path.
- It may register multiple triggers, aliases, timers, and GMCP callbacks, so it
  is more than a single behavior.
- It is technically a Luau chunk, but **module** is misleading in v1: there is
  no `require`, import graph, exports, or package system.
- Do not introduce script/module/package as parallel hierarchies now. That is
  vocabulary without a current distinction.

So `/scripts` is the right list command for v1.

If a future release needs distribution or multi-file imports:

```text
package = distribution container (one file or a directory)
script  = one loaded code file inside it
module  = a file inside a multi-file package, once imports/exports exist
```

A package is not a replacement word for a script. A manifest is not needed for
a single-file package, and is only useful once dependencies, install/update, or
capabilities exist.

## Commands

Keep the existing top-level `/load` and add its natural siblings:

```text
/load <path>      load a new script; error if already loaded
/reload <path>    replace a loaded script; error if not loaded
/unload <path>    remove a loaded script; error if not loaded
/scripts          list loaded scripts and registration counts
```

Paths are absolute or relative to the client process working directory. The
canonical path is the script identity.

Example:

```text
/scripts
1. /Users/mdr/code/halbarad/mume_dev/scripts/tea.luau
   triggers=0 aliases=1 timers=1 gmcp=0

/reload mume_dev/scripts/tea.luau
/unload mume_dev/scripts/tea.luau
```

`/load` stays explicit. It does not silently reload an existing path; that is
what `/reload` is for.

Scripts can declare a one-line load banner:

```lua
script_banner("Type `tea` to start a cup")
```

Successful lifecycle notices use it:

```text
Loaded: mume_dev/scripts/tea.luau [Type `tea` to start a cup]
Reloaded: mume_dev/scripts/tea.luau [Type `tea` to start a cup]
Unloaded: mume_dev/scripts/tea.luau
```

The banner is trimmed, must be single-line, and the last call wins. An empty
banner omits the brackets. A failed reload keeps the previous banner.

## Lifecycle

```mermaid
stateDiagram-v2
  [*] --> Loaded: /load
  Loaded --> Loaded: /reload success
  Loaded --> Loaded: /reload failure (old stays)
  Loaded --> [*]: /unload
```

| Command | Not loaded | Loaded | Failure behavior |
| --- | --- | --- | --- |
| `/load` | loads | error | no partial registrations |
| `/reload` | error | replaces | old script remains active |
| `/unload` | error | removes | — |

## Script records

Rules, timers, and callbacks must be owned by a script generation, not just by a
path string. A reload creates a new generation; the old generation is removed
only after the new one succeeds.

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

Rule and timer ownership must carry the generation so unload and successful
reload can remove exactly one script's registrations.

## Load

1. Canonicalize the path.
2. Reject if the path is already loaded.
3. Read and compile the source.
4. Execute under a new generation.
5. On failure, truncate any registrations created by the attempt and leave
   existing scripts untouched.
6. On success, record the canonical path and generation.

This preserves the current load transaction behavior.

## Reload

1. Canonicalize the path; require it to be loaded.
2. Read and compile the new source. A compile failure leaves the old script
   untouched.
3. Execute the new source under a **new generation**.
4. If execution fails, discard the new generation's registrations; the old
   generation remains active.
5. On success, remove the old generation's registrations and replace the record.

During step 3, old and new registrations briefly coexist, but the host does not
dispatch events while loading, so there is no interleaving.

Compile before mutating. Execute new before deleting old. This gives the
important property: **a failed reload never leaves the user with no script.**

## Unload

1. Canonicalize the path; require it to be loaded.
2. Remove the generation's triggers, aliases, timers, GMCP receive callbacks,
   and GMCP ready callbacks.
3. Remove the loaded record.

Unload does **not** undo:

- globals set by the script
- closures still referenced by other scripts
- external side effects

The VM remains alive. True isolation would require per-script environments and
is deferred.

## Script-owned registrations

Every registration needs an owner:

- triggers
- aliases
- timers (`after`, `every`)
- GMCP receive callbacks
- GMCP ready callbacks

`echo`, `send`, and `send_gmcp` are actions, not registrations; they do not need
ownership. Load-time actions emitted by a script are forwarded normally.

`gmcp.register` / `gmcp.unregister` are ready-time actions, not load-time
actions. Scripts call them inside `gmcp.on_ready`; calling them before GMCP is
ready is a script error. `gmcp.on_ready` runs immediately if GMCP is already
ready, so `/load` during a session still registers modules.

## Failure and logging

- `/load` failure: log path and error; no registrations.
- `/reload` compile failure: log; old script stays.
- `/reload` execution failure: log; new registrations discarded; old stays.
- `/unload` failure: log; nothing removed.
- Status messages remain user-facing; tracing remains the diagnostic record.

## Reconnect and restart

- Reconnect keeps the same `ScriptedEngine`, VM, loaded records, and script
  state.
- Process restart starts fresh; no loaded scripts are restored automatically.
- There is no persistence or startup directory in this slice.

## Testing

- load twice -> error
- reload unloaded path -> error
- unload unloaded path -> error
- unload removes triggers, aliases, timers, and GMCP callbacks
- reload replaces registrations without duplicate firing
- reload compile failure leaves old script active
- reload runtime failure leaves old script active
- reload resets timers from the old generation
- `/scripts` reports canonical paths and counts
- relative and absolute paths resolve consistently
- reconnect preserves loaded records
- restart starts empty

## Open issues

- B-066: `/reload` and `/unload` canonicalize the path before lookup, so a
  deleted or moved file cannot be reloaded/unloaded by its old path.
- B-067: `gmcp.register` / `gmcp.unregister` are actions, not owned
  registrations; unloading a script does not automatically send
  `Core.Supports.Remove`.
- B-068: there is no `on_unload` hook for script cleanup.

## Accepted limitations

- Reload is transactional for registrations, not for arbitrary Lua globals or
  external side effects. A failed reload can still leave global mutations.
- Script identity is the canonical path; there are no stable names yet.
- There is no filesystem watcher or automatic reload.

## Deferred

- filesystem watcher / auto-reload
- reload-all
- dependency/package reload
- per-script environments
- stable user-facing script names instead of paths
- `/script` package namespace

## Implementation order

1. Add script records and generation ownership.
2. Add `/scripts`.
3. Add `/unload`.
4. Add `/reload`.
5. Add command help/completion and tests.
