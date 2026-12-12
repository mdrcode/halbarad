# Shell Variables

**Status:** proposed
**Last updated:** 2026-12-12
**Related:** `plan/gmcp-dock.md`, `plan/scripting-lifecycle.md`,
`plan/backlog.md` B-069

## Goal

Remove MUD-specific live-data handling from Rust.

Lua scripts own MUD semantics and publish named **shell variables**. Users bind
those variables to **shell surfaces** through shell configuration. Rust owns
layout, rendering, and generic template expansion only.

```text
GMCP / MUD facts
  -> Lua provider script
  -> shell variables          char_status, room_chars, target
  -> user shell bindings      status_left = "${char_status}"
  -> shell surfaces           dock, title, prompt, banner, ...
```

A script should not need to know whether `char_status` appears in the dock,
title, or somewhere else.

## Terminology

- **Shell variable:** a named string published by a script.
- **Binding:** a shell-config template that places variables into a surface.
- **Provider:** a Lua script that publishes variables.
- **Surface:** a generic shell location such as `title`, `status_left`,
  `status_right`, or `status2`.
- **Built-in variable:** a read-only value supplied by Rust, such as
  `endpoint`, `status`, `mode`, or `prompt`.

`dock` remains a layout/render concept. It is one consumer of shell bindings,
not the name of the data layer.

## Script API

```lua
shell.set("char_status", concat_non_empty(wounded, poisoned, slept))
shell.set("room_chars", room_text)
shell.set("target", target)
shell.clear("target")
```

Rules:

- Values are strings. Scripts convert numbers and booleans.
- `shell.clear(name)` removes the variable if the current script owns it.
- A script may publish multiple variables.
- Provider scripts should use a namespace once packages exist, e.g.
  `mume.char_status`. Flat names remain valid for local scripts.
- Collision policy: last writer wins, with a warning. Ownership is tracked so
  unload/reload removes only variables still owned by that generation.
- Values are display text. The shell sanitizes control sequences; scripts do
  not inject terminal control codes.

## Shell bindings

Bindings live in user shell configuration, not in provider scripts.

Initial surface set:

```toml
[shell.bindings]
title = "${title}"
status_left = "${char_status}"
status_right = "${connection_status}"
status2 = "${room_chars}"
```

Future surfaces can include:

```toml
prompt = "${prompt}"
banner = "${banner}"
top_left = "${target}"
```

Expansion rules:

- `${name}` expands once.
- Missing variables expand to an empty string.
- Built-in variables are read-only and take precedence over script variables
  with the same name.
- No recursive expansion.
- Templates may contain styling; variable values are plain text.

The current `ShellConfig` is Rust-only. This plan introduces a user config file
for bindings. TOML is the preferred format; the exact loader is part of the
implementation slice.

## Rust model

```rust
pub struct ShellVars {
    values: BTreeMap<String, String>,
}

pub struct ShellBindings {
    pub title: String,
    pub status_left: String,
    pub status_right: String,
    pub status2: String,
}
```

Host-side ownership:

```rust
struct ShellVar {
    value: String,
    script_generation: u64,
}

shell_vars: BTreeMap<String, ShellVar>
```

The shell receives a consistent `ShellVars` snapshot through a typed action.
The host emits a new snapshot when a script changes a variable, and after
reload/unload.

## Action flow

```text
script callback
  -> shell.set / shell.clear
  -> host-owned variable map
  -> ShellAction::ShellVars(snapshot)
  -> shell state stores snapshot
  -> bindings expand into surfaces
```

The host does not read arbitrary Lua globals. Only explicitly published
variables cross the boundary.

## Lifecycle

- `shell.set` tags the value with the current script generation.
- Successful reload removes the old generation's variables, then keeps the new
  generation's values.
- Failed reload discards the new generation's variable changes; the old
  generation remains active.
- Unload removes variables still owned by that generation.
- A variable overwritten by another script keeps its new owner.
- Built-in variables are never removed by script lifecycle.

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

1. Add `shell.set` / `shell.clear`, host variable storage, and
   `ShellAction::ShellVars`.
2. Add shell bindings and `${name}` expansion. Keep current templates working
   during migration.
3. Add a MUD provider script that publishes `char_status`, `room_chars`, and
   `title` from GMCP.
4. Switch the dock surfaces to bindings.
5. Remove Rust dock formatting:
   - `vitals_template`
   - `conditions_template`
   - `room_chars_template`
   - `title_template`
   - typed `GmcpView` consumption by the dock
6. Keep generic GMCP decoding and the `gmcp` object for Lua.

The shell has no MUD-specific data until a provider script publishes it. That
is intentional.

## Tests

- `shell.set` publishes and expands a variable.
- `shell.clear` removes it.
- missing variables expand empty.
- built-ins cannot be overwritten.
- collision: last writer wins and warning is logged.
- unload removes only the owning generation's variables.
- successful reload replaces variables.
- failed reload leaves old variables active.
- bindings expand into title and status surfaces.
- control sequences in values are sanitized.
- config file loads bindings; invalid config falls back safely.

## Open issues

- Config file format and path; TOML is preferred but not yet wired.
- Variable namespacing for packages.
- Collision warning policy.
- Sanitization rules for ANSI/control characters.
- Whether provider scripts can ship default bindings that users override.
- Whether a MUD profile is auto-loaded or manually loaded.

## Deferred

- arbitrary shell widgets
- recursive templates
- script-defined layout
- retained script UI
- package-provided binding presets
