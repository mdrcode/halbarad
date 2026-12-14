# Shell Variables

**Status:** core complete; Lua provider, bindings, and dock content rows landed
**Last updated:** 2026-12-12
**Related:** `plan/archive/gmcp-dock.md`, `plan/session-lifecycle.md`,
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
  -> user shell templates     content3.left = "${mume_char_status}"
  -> shell surfaces           dock content rows, input, title, banner, ...
```

A script should not need to know whether `mume_char_status` appears in the dock,
title, or somewhere else.

## Implementation status

- Lua globals are read on demand; there is no host-owned variable map.
- `ConfigDocument` (app layer) parses the TOML document; the shell only returns
  control outcomes. The app supervisor owns the connection, engine, and shell
  lifecycle, so `/config` can replace shell config without killing the session.
  Today `endpoint`, `scripts`, `[gmcp]`, `[shell]`, `[shell.dock]`,
  `[shell.keys]`, and `[shell.bindings]` are understood. `[shell.dock]` owns
  `content1` through `content4` and the `input` row.
- Config `scripts = [...]` paths load on startup and reload on `/config`,
  resolved relative to the config file. Failed reloads keep the old script.
- `${name}` expansion, built-in precedence, missing-value emptiness, and value
  sanitization are implemented.
- Tick polling updates only referenced names and marks the shell dirty on change; the app supplies the snapshot and the shell owns sanitization and change detection.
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
  are handled separately. Empty means no urgent condition. The MUME profile
  renders it in `content1.right` ahead of `${completion}`.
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
- **Surface:** a generic shell location such as `title`, a dock row slot
  (`content1.left`, `content3.right`), or an input leader.
- **Built-in variable:** a read-only value supplied by Rust, such as
  `endpoint`, `app_status`, `mode`, `prompt`, or `completion`.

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

- Shell templates reference globals by name.
- Only referenced names are read.
- Missing or unrenderable values expand to empty.
- Values are display text. The shell sanitizes control sequences.
- Unload/reload does not clear globals. Stale values are accepted by design.
- Reload is not transactional for globals.
- Multiple scripts assigning the same global: last write wins.
- The MUME provider namespaces its globals, e.g. `mume_char_status` and
  `mume_room_chars`. Flat names remain valid for other scripts.

## Shell dock and bindings

Templates live in user shell configuration, not in provider scripts. Dock
content rows use `[shell.dock.content1]` through `[shell.dock.content4]`; the
input row uses `[shell.dock.input]`. `[shell.bindings]` remains for non-dock
surfaces such as the terminal title.

Initial surface set:

```toml
[shell.dock]
order = ["content1", "input", "content2", "content3", "content4"]

[shell.dock.content1]
base_style = "\u001b[2m"
left = "\u001b[0m${prompt}\u001b[0m"
right = "${mume_char_critical} ${completion}"

[shell.dock.content2]
fill = "─"
base_style = "\u001b[2m"

[shell.dock.content3]
left = "${mume_target_status}"
right = "${mume_char_status}"

[shell.dock.content4]
right = "${mume_room_chars}"

[shell.dock.input]
leader = "\u001b[36m❯\u001b[0m "

[shell.bindings]
title = "${mume_app_title}"
```

`base_style` is an ANSI SGR prefix applied to the whole content row. Individual
slots carry their own ANSI and must cancel the base style when they need to.
`mume_dev/mume.toml` enables these templates and auto-loads the provider:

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
`endpoint`, `scripts`, `[gmcp]`, `[shell]`, `[shell.dock]`, `[shell.keys]`, and
`[shell.bindings]` are understood. `/config` asks the app to reload; the app
parses the document and re-creates the shell with the new configuration, leaving
the connection and engine alive. A connected session ignores
the document's `endpoint`; after `/disconnect`, a config endpoint reconnects.
Same-endpoint reconnect keeps the engine; a different endpoint gets a new engine
and no scripts. `/connect` never loads scripts. See
[session lifecycle](session-lifecycle.md). `/connect <endpoint>` and
`/disconnect` are also shell outcomes handled by the app. A failed parse keeps
the active shell config and recreates the shell with it. A successful load
replaces known config; absent known sections reset to their defaults. The new
shell recomputes referenced names, clears the snapshot, and the next tick pulls
values. `mume_dev/mume.toml` is a starter file.

Additional surfaces can use the existing content-row slots or add a new row in
the renderer/config layer. Provider scripts do not need to know which slot a
global is bound to.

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
}

pub struct InputRow {
    pub leader: String,
    pub secret_leader: String,
    pub busy_leader: Vec<String>,
}

pub struct ContentRow {
    pub fill: String,
    pub base_style: String,
    pub left: String,
    pub center: String,
    pub right: String,
    pub hide_if_empty: bool,
}

pub struct DockLayout {
    pub blank_before: bool,
    pub rows: [ContentRow; 4],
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
while composing; it does not own subscription state. The app queries
`engine.shell_vars(shell.shell_var_names())` and pushes the snapshot into the
shell through `ShellState::set_shell_vars`. `ScriptedEngine` implements
`shell_vars` by reading `Lua::globals()` and looking up only those names. If no
shell template references variables, the app skips the query and the shell
does not call into Lua at all. Non-string, non-number, and non-boolean globals
are ignored.

## Render invalidation

The renderer is event-driven and only draws when `dirty` is true. Lua globals
do not emit actions, so the app polls the referenced variables on the existing
tick:

```text
tick
  -> if shell templates reference names:
       next = engine.shell_vars(shell.shell_var_names())
       if shell.set_shell_vars(next):
           dirty = true
  -> render uses the last snapshot
```

This keeps rendering event-driven from the user's perspective while making
global changes visible within one tick. Implemented by the app tick calling
`engine.shell_vars` and `ShellVars::update`; the shell sanitizes values and
detects changes.

If no shell template references variables, no Lua call and no comparison occur.

## Refresh cadence

Shell variables are tick-driven, like script timers. See
[shell tick](shell-tick.md) for the 25 ms decision:

- Shell variables refresh at most once per shell tick (25 ms nominal).
- There is no sub-tick variable refresh guarantee.
- Timer callbacks run before the variable snapshot on that tick, so a timer's
  global changes are visible in the same tick.
- A global changed by a server-event callback is visible on the next tick,
  unless some other action marks the shell dirty sooner.
- If no shell template references variables, no Lua access occurs.

## Surfaces

Initial surfaces:

| Surface | Current use |
| --- | --- |
| `title` | terminal/window title |
| `content1.left` | live server prompt |
| `content1.right` | critical status and completion preview |
| `content2.fill` | horizontal rule |
| `content3.left` | target status |
| `content3.right` | character status |
| `content4.right` | room occupants |
| `input.leader` | idle input leader |

`DockOrder` orders `content1` through `content4` plus the single `input` row.
`DockLayout` owns row configuration. `render_dock` owns wrapping, reservation,
`base_style`, and cursor placement. Adding a surface is a renderer/config change,
not a provider-script change.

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
   schema (`[shell]`, `[shell.dock]`, `[shell.keys]`, `[shell.bindings]`).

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
- Dock content rows expand `left`, `center`, and `right` templates.
- `base_style` applies to labels and fill; slot ANSI resets and base style is
  reapplied between segments.
- `hide_if_empty` omits an empty content row.
- `${completion}` is available to row templates without a separate
  `completion_template` config key.
- The MUME profile binds `mume_char_critical` in `content1.right`.

## Open issues

- Variable naming/namespacing for packages.
- Keep the config schema documented as `[shell]`, `[shell.dock]`,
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
