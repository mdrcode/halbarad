# Shell Variables

**Status:** active; core data layer and bindings implemented, typed GMCP
migration remains
**Last updated:** 2026-12-12
**Related:** `plan/gmcp-dock.md`, `plan/scripting-lifecycle.md`,
`plan/backlog.md` B-069

## Goal

Remove MUD-specific live-data handling from Rust.

Lua scripts own MUD semantics and publish named **Lua globals**. Users bind those
globals to **shell surfaces** through shell configuration. Rust owns layout,
rendering, template expansion, and a lazy global snapshot only.

```text
GMCP / MUD facts
  -> Lua provider script
  -> Lua globals             char_status, room_chars, target
  -> user shell bindings      status_left = "${char_status}"
  -> shell surfaces           dock, title, prompt, banner, ...
```

A script should not need to know whether `char_status` appears in the dock,
title, or somewhere else.

## Implementation status

- Lua globals are read on demand; there is no host-owned variable map.
- `ConfigDocument` (app layer) parses the TOML document; the shell only returns
  control outcomes. The app supervisor owns the connection, engine, and shell
  lifecycle, so `/config` can replace bindings without killing the session.
  Today `endpoint` and `[shell.bindings]` are understood.
- `${name}` expansion, built-in precedence, missing-value emptiness, and value
  sanitization are implemented.
- Tick polling updates only referenced names and marks the shell dirty on change.
- Typed GMCP formatting remains as the fallback when a surface binding is empty.
- TUI smoke coverage loads config and a script, then observes globals in the
  dock and title.

## Terminology

- **Shell variable:** a named Lua global, read by name.
- **Binding:** a shell-config template that places variables into a surface.
- **Provider:** a Lua script that assigns globals.
- **Surface:** a generic shell location such as `title`, `status_left`,
  `status_right`, or `status2`.
- **Built-in variable:** a read-only value supplied by Rust, such as
  `endpoint`, `status`, `mode`, or `prompt`.

`dock` remains a layout/render concept. It is one consumer of shell bindings,
not the name of the data layer.

## Data source

Lua globals are the source of truth:

```lua
char_status = concat_non_empty(wounded, poisoned, slept)
room_chars = room_text
target = "smuggler"
```

There is no `shell.set` API and no host-owned variable map.

Rules:

- Bindings reference globals by name.
- Only referenced names are read.
- Missing or unrenderable values expand to empty.
- Values are display text. The shell sanitizes control sequences.
- Unload/reload does not clear globals. Stale values are accepted by design.
- Reload is not transactional for globals.
- Multiple scripts assigning the same global: last write wins.
- Provider scripts should namespace names once packages exist, e.g.
  `mume_char_status`. Flat names remain valid.

## Shell bindings

Bindings live in user shell configuration, not in provider scripts.

Initial surface set:

```toml
[shell.bindings]
title = "${title}"
status_left = "${char_status}"
status_right = "${status}"
status2 = "${room_chars}"
```

Shell config loads at runtime:

```text
/config mume_dev/mume.toml
```

The whole TOML document is parsed; unknown sections and keys are ignored. Today
`endpoint` and `[shell.bindings]` are understood. `/config` asks the app to
reload; the app parses the document and re-creates the shell with the new
bindings, leaving the connection and engine alive. A connected session ignores
the document's `endpoint`; after `/disconnect`, a config endpoint reconnects.
`/connect <endpoint>` and `/disconnect` are also shell outcomes handled by the
app. A failed parse keeps the active bindings and recreates the shell with them.
A successful load replaces known config; absent known sections reset to their
defaults. The new shell recomputes referenced names, clears the snapshot, and
the next tick pulls values. `mume_dev/mume.toml` is a starter file.

Future surfaces can include:

```toml
prompt = "${prompt}"
banner = "${banner}"
top_left = "${target}"
```

Expansion rules:

- `${name}` expands once.
- Missing `${name}` variables expand to an empty string.
- Legacy `{name}` templates keep their previous behavior: unknown names remain
  literal.
- Built-in variables are read-only and take precedence over script globals
  with the same name.
- No recursive expansion.
- Templates may contain styling; variable values are plain text. ANSI/control
  sequences in values are stripped at the shell boundary.
- Built-in names are never read from Lua.

## Rust model

```rust
pub struct ShellBindings {
    pub title: String,
    pub status_left: String,
    pub status_right: String,
    pub status2: String,
}

// app layer
pub struct ConfigDocument {
    pub endpoint: Option<String>,
    pub bindings: ShellBindings,
}

pub trait MudEngine {
    // ...
    fn shell_vars(&self, names: &[String]) -> BTreeMap<String, String> {
        BTreeMap::new()
    }
}
```

`ShellVars` (in `state/vars.rs`) owns the unique referenced names and the
current sanitized snapshot. `DisplayState` receives the snapshot by reference
while composing; it does not own subscription state. `ScriptedEngine`
implements `shell_vars` by reading `Lua::globals()` and looking up only those
names. If no bindings reference variables, the shell does not call into Lua at
all. Non-string, non-number, and non-boolean globals are ignored.

## Render invalidation

The renderer is event-driven and only draws when `dirty` is true. Lua globals
do not emit actions, so the shell polls the referenced variables on the existing
tick:

```text
tick
  -> if bindings reference names:
       next = engine.shell_vars(names)
       if next != state.shell_vars:
           state.shell_vars = next
           dirty = true
  -> render uses the last snapshot
```

This keeps rendering event-driven from the user's perspective while making
global changes visible within one tick. Implemented by `ShellVars::poll`, called
from `ShellState` and the tick branch of `run_loop`.

If no bindings reference variables, no Lua call and no comparison occur.

## Refresh cadence

Shell variables are tick-driven, like script timers. See
[shell tick](shell-tick.md) for the 25 ms decision:

- Bindings refresh at most once per shell tick (25 ms nominal).
- There is no sub-tick binding refresh guarantee.
- Timer callbacks run before the variable snapshot on that tick, so a timer's
  global changes are visible in the same tick.
- A global changed by a server-event callback is visible on the next tick,
  unless some other action marks the shell dirty sooner.
- If no bindings reference variables, no Lua access occurs.

## Surfaces

Initial surfaces:

| Surface | Current use |
| --- | --- |
| `title` | terminal/window title |
| `status_left` | left side of the status row |
| `status_right` | right side of the status row |
| `status2` | secondary status row |

The existing `DockOrder` and `render_dock` stay generic. No new dock slots are
required for the first slice.

## Migration

1. Add `ShellVarSource`, the binding parser, and tick invalidation.
2. Add shell bindings and `${name}` expansion. Keep current templates working
   during migration.
3. Add a MUD provider script that assigns `char_status`, `room_chars`, and
   `title` from GMCP.
4. Switch the dock surfaces to bindings.
5. Remove Rust dock formatting:
   - `vitals_template`
   - `conditions_template`
   - `room_chars_template`
   - `title_template`
   - typed `GmcpView` consumption by the dock
6. Keep generic GMCP decoding and the `gmcp` object for Lua.

The shell has no MUD-specific data until a provider script assigns it. That is
intentional.

## Tests

- binding expansion reads a global and renders it.
- missing globals expand empty.
- built-ins cannot be overwritten.
- only referenced globals are read.
- tick polling marks dirty when a global changes.
- unchanged globals do not mark dirty.
- non-string/number/boolean globals are ignored or converted predictably.
- control sequences in values are sanitized.
- unload leaves stale values (documented behavior).
- `/config` reloads the document; invalid paths keep the active config.
- `/disconnect` keeps the shell running; `/connect` replaces the transport.
- A config endpoint applies only while disconnected.

## Open issues

- Variable naming/namespacing for packages.
- Define the broader config schema; today only `[shell.bindings]` is understood.
- Whether provider scripts can ship default bindings that users override.
- Whether a MUD profile is auto-loaded or manually loaded.
- Polling cost if a profile references many globals.
- Migrating title/status surfaces off typed GMCP once a provider script ships.

## Deferred

- arbitrary shell widgets
- recursive templates
- script-defined layout
- retained script UI
- package-provided binding presets
