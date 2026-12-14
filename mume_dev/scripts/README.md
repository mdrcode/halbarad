# Sample scripts

Load these from the repo root:

```text
/load mume_dev/scripts/hello.luau
/load mume_dev/scripts/companion.luau
/load mume_dev/scripts/loot.luau
/load mume_dev/scripts/vitals.luau
/load mume_dev/scripts/dice.luau
/load mume_dev/scripts/haiku.luau
/load mume_dev/scripts/tea.luau
/load mume_dev/scripts/sparkle.luau
/load mume_dev/scripts/target.luau
/load mume_dev/scripts/room_chars.luau
/load mume_dev/scripts/shell_vars.luau
/load mume_dev/scripts/combat.luau
/load mume_dev/scripts/herbs.luau
/load mume_dev/scripts/xp_per_kill.luau
```

Most files are standalone; load any subset. `shell_vars.luau` requires
`room_chars.luau` to be loaded first. `/load` is load-only: no hot reload, and
loading the same path twice is an error. Paths are relative to the client
process working directory.

| Script | What it does | Try |
| --- | --- | --- |
| `hello.luau` | Greets you, welcomes rooms, gives a random hello. | `hi` |
| `companion.luau` | Mochi the pocket critter reacts to loot and gets hungry. | `pet`, `feed` |
| `loot.luau` | Keeps a small ledger of things you pick up. | `lootlog` |
| `vitals.luau` | Draws a heart bar from GMCP `Char.Vitals`. | Needs a GMCP server |
| `dice.luau` | Rolls dice locally. | `roll`, `roll 2d6` |
| `haiku.luau` | Prints a random haiku. | `haiku` |
| `tea.luau` | Starts a three-minute tea timer. | `tea` |
| `sparkle.luau` | Sparkles at anything you name. | `sparkle`, `sparkle the cat` |
| `target.luau` | Remembers a kill target. | `t goblin`, then `k`/`2`; `t0` clears; `xx` examines; `sh` shoots |
| `room_chars.luau` | Owns Room.Chars and Group state; publishes `mume_room_chars`. | Load before `shell_vars.luau` |
| `shell_vars.luau` | Char/Comm provider for title, status, and channels. | Load after `room_chars.luau` |
| `combat.luau` | Notifies once when `Char.Vitals` transitions into fighting. | Needs a GMCP server |
| `herbs.luau` | Appends the herb short name to its room description. | `look` at a herb |
| `xp_per_kill.luau` | Appends XP to kill lines and records recent kills. | `kills`, `kills 20` |

## Output convention

End meaningful command output with a blank line (`echo("")`) so later
transcript text does not butt directly against it.

GMCP registration is lifecycle-gated: call `gmcp.register` inside
`gmcp.on_ready`. Calling it at load time is an error. `gmcp.on_ready` runs
immediately when GMCP is already ready, so loading a script mid-session still
registers its modules.

## Shell dock and bindings

Lua globals can feed shell surfaces without changing Rust. The config file is a
normal TOML document; unknown sections are ignored. Today `endpoint`, `scripts`,
`[shell.dock]`, and `[shell.bindings]` are understood. `[shell.dock]` owns the
ordered `content1` through `content4` rows and the `input` row. Each content row
has `fill`, `base_style`, `left`, `center`, `right`, and `hide_if_empty`.
`base_style` is an ANSI SGR prefix applied to the whole row; individual slots
carry their own ANSI and must cancel the base style when they need to.
`mume_dev/mume.toml` enables the MUME bindings and auto-loads the GMCP provider:

```text
cargo run -- --config mume_dev/mume.toml
```

Or at runtime:

```text
/config mume_dev/mume.toml
```

Script paths are resolved relative to the config file. Re-running `/config`
reloads the listed scripts; a failed reload keeps the previous generation.

```lua
mume_char_status = "poisoned"
mume_room_chars = "an orc"
mume_app_title = "Halbarad"
```

The shell reads only the globals named by bindings and dock templates and
refreshes them on the 25 ms tick. Missing globals render as empty strings; an
empty binding hides that surface, and a content row with `hide_if_empty = true`
is omitted when its fill and slots are empty. `${app_status}`, `${endpoint}`,
`${mode}`, `${prompt}`, and `${completion}` are built-in values.

Scripts can request desktop notifications:

```lua
notify("You have been poisoned")
notify("MUME", "You have been poisoned")
```

Notifications are background-only by default. Configure them with:

```toml
[shell.notifications]
when = "background" # never | background | always
```

`never` disables notifications; `always` ignores focus. Focus is assumed until
the terminal reports otherwise, so `background` delivers only after a focus-loss
report; terminals that never report focus will not deliver background
notifications. Use `always` for those terminals. Policy skips are silent; a
terminal write failure is fatal to the shell. `notify` is runtime-only: calls
made while a script is loading are ignored.

`room_chars.luau` registers `Room.Info`, `Room.Chars`, and `Group`, maintains
their state, and publishes:

- `mume_room_chars` — current room occupants; group members are hidden only when their entry has at least one `labels` value. Labels match `Group.label`; unlabelled group entries fall back to exact name plus matching `mapid`. Target/fighting-target/hidden markers and exact-label `Nx` folding apply.

`shell_vars.luau` registers `Char.Name`, `Char.Vitals`, and `Comm.Channel`, and
publishes:

- `mume_app_title` — terminal title with threat, character, MUD, and vitals.
- `mume_char_status` — mood, position, and active conditions.
- `mume_char_critical` — urgent self conditions: `snared`, `bashed`, `blind`, `slept`, `wound`, `poison`, `hunger`, `thirst`. Health and position are separate. Empty when nothing is urgent.

`target.luau` publishes `mume_target_status` as `target: <name>`, or `target:` when empty.

Notes:

- `script_banner("...")` sets the optional `[banner]` in the
  `Loaded: <path> [banner]` notice. It must be called while the script loads,
  must be a single line, and the last call wins. Empty text means no banner.
- `echo` is display-only and does not feed triggers.
- These aliases do not send anything to the server unless a script calls `send`.
- Config-loaded scripts cannot `send` at load time; the action is ignored with a
  notice. Send from a trigger, timer, or other runtime callback.
- `companion.luau` and `loot.luau` both watch the same loot lines; load one if
  you want a quieter transcript.
