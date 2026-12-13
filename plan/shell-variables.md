# Shell Variables

**Status:** core complete; Lua provider and bindings landed; profile auto-load
remains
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
  -> Lua globals             mume_char_status, mume_room_chars, target
  -> user shell bindings      status1_left = "${mume_char_status}"
  -> shell surfaces           dock, title, prompt, banner, ...
```

A script should not need to know whether `mume_char_status` appears in the dock,
title, or somewhere else.

## Implementation status

- Lua globals are read on demand; there is no host-owned variable map.
- `ConfigDocument` (app layer) parses the TOML document; the shell only returns
  control outcomes. The app supervisor owns the connection, engine, and shell
  lifecycle, so `/config` can replace shell config without killing the session.
  Today `endpoint`, `scripts`, `[gmcp]`, `[shell]`, `[shell.chrome]`,
  `[shell.keys]`, and `[shell.bindings]` are understood.
- Config `scripts = [...]` paths load on startup and reload on `/config`,
  resolved relative to the config file. Failed reloads keep the old script.
- `${name}` expansion, built-in precedence, missing-value emptiness, and value
  sanitization are implemented.
- Tick polling updates only referenced names and marks the shell dirty on change.
- `mume_dev/scripts/room_chars.luau` owns `Room.Info`, `Room.Chars`, and
  `Group` state and publishes `mume_room_chars`. Room chars are excluded only
  when they have at least one label and are identified as group members.
  Unlabelled group entries fall back to exact name plus matching `mapid`.
  `fighting` targets are resolved to names.
- `mume_dev/scripts/shell_vars.luau` owns `Char.Name`, `Char.Vitals`, and
  `Comm.Channel`, and publishes `mume_app_title`, `mume_char_status`, and
  `mume_char_critical`. It requires `room_chars.luau` to be loaded first.
- `mume_char_critical` is a space-separated condition list: `snared`, `bashed`,
  `blind`, `slept`, `wound`, `poison`, `hunger`, `thirst`. Health and position
  are handled separately. Empty means no urgent condition.
- `mume_dev/scripts/target.luau` publishes `mume_target_status` as
  `target: <name>`, or `target:` when empty.
- Typed GMCP dock formatting was removed. Empty bindings hide their surface;
  the shell no longer formats GMCP state.
- TUI smoke coverage loads config and the provider, then observes GMCP-driven
  globals in the dock and title.

## Terminology

- **Shell variable:** a named Lua global, read by name.
- **Binding:** a shell-config template that places variables into a surface.
- **Provider:** a Lua script that assigns globals.
- **Surface:** a generic shell location such as `title`, `status1_left`,
  `status1_right`, `status2_left`, or `status2_right`.
- **Built-in variable:** a read-only value supplied by Rust, such as
  `endpoint`, `app_status`, `mode`, or `prompt`.

`dock` remains a layout/render concept. It is one consumer of shell bindings,
not the name of the data layer.

## Data source

Lua globals are the source of truth:

```lua
mume_char_status = concat_non_empty(wounded, poisoned, slept)
mume_room_chars = room_text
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
- The MUME provider namespaces its globals, e.g. `mume_char_status` and
  `mume_room_chars`. Flat names remain valid for other scripts.

## Shell bindings

Bindings live in user shell configuration, not in provider scripts.

Initial surface set:

```toml
[shell.bindings]
title = "${mume_app_title}"
status1_left = "${mume_char_status}"
status1_right = "${app_status}"
status2_left = ""
status2_right = "${mume_room_chars}"
```

`mume_dev/mume.toml` enables these bindings and auto-loads the provider:

```toml
scripts = ["scripts/target.luau", "scripts/room_chars.luau", "scripts/shell_vars.luau"]
```

```text
cargo run -- --config mume_dev/mume.toml
```

Or at runtime:

```text
/config mume_dev/mume.toml
```

Script paths are relative to the config file. `/config` reloads listed scripts;
a failed reload keeps the previous generation.

Shell config loads at runtime:

```text
/config mume_dev/mume.toml
```

The whole TOML document is parsed; unknown sections and keys are ignored. Today
`endpoint`, `scripts`, `[gmcp]`, `[shell]`, `[shell.chrome]`, `[shell.keys]`, and
`[shell.bindings]` are understood. `/config` asks the app to reload; the app
parses the document and re-creates the shell with the new configuration, leaving
the connection and engine alive. A connected session ignores
the document's `endpoint`; after `/disconnect`, a config endpoint reconnects.
`/connect <endpoint>` and `/disconnect` are also shell outcomes handled by the
app. A failed parse keeps the active shell config and recreates the shell with it.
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

- All shell templates use `${name}`.
- `${name}` expands once.
- Missing `${name}` variables expand to an empty string.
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
    pub status1_left: String,
    pub status1_right: String,
    pub status2_left: String,
    pub status2_right: String,
}

// app layer
pub struct ConfigDocument {
    pub endpoint: Option<String>,
    pub shell: ShellConfig,
    pub scripts: Vec<PathBuf>,
    pub gmcp_packages: Option<Vec<String>>,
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
| `status1_left` | left side of the primary status row |
| `status1_right` | right side of the primary status row |
| `status2_left` | left side of the secondary status row |
| `status2_right` | right side of the secondary status row |

The existing `DockOrder` and `render_dock` stay generic. No new dock slots are
required for the first slice.

## Migration

Complete:

1. Added the binding parser and tick invalidation.
2. Added shell bindings and `${name}` expansion.
3. Added the MUME provider scripts (`mume_dev/scripts/room_chars.luau` and
   `mume_dev/scripts/shell_vars.luau`) and config-driven `scripts = [...]`
   loading.
4. Switched the dock surfaces to bindings.
5. Removed Rust dock formatting:
   - `vitals_template`
   - `conditions_template`
   - `room_chars_template`
   - `title_template`
   - typed `GmcpView` consumption by the dock
6. Kept generic GMCP decoding and the `gmcp` object for Lua.
7. Removed typed MUME GMCP state/actions from the engine; Lua owns gameplay
   semantics and the engine owns framing, Core lifecycle, MSSP, and MSDP.
8. Added configurable GMCP packages (`[gmcp] packages`) and the shell config
   schema (`[shell]`, `[shell.chrome]`, `[shell.keys]`).

The shell has no MUD-specific live data until a provider script assigns it.
That is intentional.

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
- The MUME provider maps GMCP `Char.Name`, `Char.Vitals`, `Group`, `Room.Chars`,
  and `Room.Info` into bound globals.
- A config `scripts` list loads providers on startup and reloads them on
  `/config`; relative paths resolve from the config file. Failed reloads keep
  the old script.

## Open issues

- Variable naming/namespacing for packages.
- Keep the config schema documented as `[shell]`, `[shell.chrome]`,
  `[shell.keys]`, `[shell.bindings]`, and `[gmcp]` grow.
- Whether provider scripts can ship default bindings that users override.
- Whether a MUD profile is auto-loaded or manually loaded.
- Polling cost if a profile references many globals.
- Auto-loading a MUD profile (config selection) instead of requiring a manual
  `--config` or `/config`. Provider scripts already auto-load from config.

## Deferred

- arbitrary shell widgets
- recursive templates
- script-defined layout
- retained script UI
- package-provided binding presets
