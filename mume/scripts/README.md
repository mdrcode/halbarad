# Sample scripts

`mume/halbarad-package.toml` is a MUD package that loads all ten sample scripts
plus the MUME shell/GMCP settings. Start Halbarad, then install and load it
explicitly from the repo root:

```text
cargo run -- localhost:4242
/packages add-local mume as mume
```

After a restart, load the installed package explicitly with `/packages load mume`.

Load them manually from the repo root:

```text
/scripts load mume/scripts/context.luau
/scripts load mume/scripts/combat.luau
/scripts load mume/scripts/room_chars.luau
/scripts load mume/scripts/shell_vars.luau
/scripts load mume/scripts/exits.luau
/scripts load mume/scripts/completion_hints.luau
/scripts load mume/scripts/herbs.luau
/scripts load mume/scripts/trophy.luau
/scripts load mume/scripts/room_id.luau
/scripts load mume/scripts/comms.luau
```

Most files are standalone; load any subset. `shell_vars.luau` requires
`room_chars.luau` to be loaded first, and `completion_hints.luau` requires
`exits.luau` to be loaded first. `comms.luau` relies on `shell_vars.luau`
enabling the advertised channels in the MUME package. `/scripts load` rejects an
already-loaded path; use `/scripts reload <path>` to reload it. `/reset` clears
the VM and all loaded scripts without disconnecting. `/scripts load` paths are
relative to the client process working directory; config script paths are
resolved relative to the config file.

| Script | What it does | Try |
| --- | --- | --- |
| `context.luau` | Sets/clears the durable character context from MUME GMCP and logout signals. | Requires `Char.Name` GMCP |
| `combat.luau` | Owns target memory, target aliases, and combat-start notifications. | `t goblin`, then `k`/`2`; `tk orc` sets and kills; `tbs wolf` sets and backstabs; `k2`–`k4` kill `2.`–`4.` of the base target, `bs2`–`bs4` backstab them, and `x2`–`x4` examine them without changing target; `tor`/`ttr`/`tan`/`tsw`/`tma`/`twg`/`tpl`/`tsn` target orc/troll/animal/shadow/man/warg/plant/snake; `to`/`tt`/`tm` target `*orc*`/`*troll*`/`*man*`; `t2` switches to `2.goblin`, `t1` restores `goblin`; `bs` backstabs; `bash`/`1` bashes target outside combat or bare while fighting; `t0` clears; `xx` examines; `sh` shoots; `vv` tracks; `zz` pursues |
| `room_chars.luau` | Owns Room.Chars and Group state; publishes `mume_room_chars`. | Load before `shell_vars.luau` |
| `shell_vars.luau` | Char/Comm provider for title, status, and channels. | Load after `room_chars.luau` |
| `exits.luau` | Owns visible room exit state and door names; publishes `mume_exits_api`. | Load before `completion_hints.luau` |
| `completion_hints.luau` | Publishes door-name completion hints from `exits.luau`. | Load after `exits.luau` |
| `herbs.luau` | Appends the herb short name to its room description. | `look` at a herb |
| `trophy.luau` | Annotates kill lines with an XP callout and records recent kills. | `kills`, `kills 20` |
| `room_id.luau` | Annotates server output and user input lines with the current `mume.room_id` from `Room.Info.id`. | Requires `Room.Info` GMCP |
| `comms.luau` | Records GMCP channel messages and browses tells, group tells, and narrates. | `tells`, `tells frodo`, `tells group`, `narrates`, optional count |

## Exit state

`exits.luau` registers `Room.Info` and `Room.UpdateExits` and owns the current
exit set. `Room.Info` replaces it, `Room.UpdateExits` merges changes with `false`
removing an exit, and durable state in `mume_exits_state` survives `/scripts
reload`. A fresh load seeds from cached `Room.Info` when available.

It also parses MMapper's hidden-door suffix appended to `Exits:`,
`Exits(emulated):`, and detailed exit listing lines:

```text
Exits: north. - e:crystallineboulder.
Exits(emulated): south, {down}. - d:boulder.
  West    - The Gentle Hills - s:hillside.
```

Entries are space-separated `dir:name(flags)` or `dir:(flags)` tokens, where
`dir` is `n`, `e`, `s`, `w`, `u`, or `d`. Entries without a door name
contribute flags/state only. It publishes `mume_exits_api` with `door_names()`
and an `on_change` callback.

## Completion hints

`completion_hints.luau` requires `exits.luau`. It subscribes to
`mume_exits_api.on_change` and publishes one completion hint per currently listed
exit door name, in sorted order. Each hint is scoped to door-action command
prefixes: `o`, `op`, `ope`, `open`, `c`, `cl`, `clo`, `clos`, `close`, `p`, `pi`,
`pic`, `pick`, `un`, `unl`, `unlo`, `unloc`, `unlock`. Exits without a `name`
field are ignored. Door names come from both GMCP `Room.Info`/`Room.UpdateExits`
and MMapper hidden-door suffixes owned by `exits.luau`.

## Communications

`comms.luau` registers `Comm.Channel`, records every `Comm.Channel.Text`
event in `mume_comms_state`, and exposes:

- `tells [player|group] [count]` — no target lists tell conversation players
  most recently updated first; a player shows their latest tells; `group` shows
  group tells.
- `narrates [count]` — shows the latest narrate/tales messages.

Lists show the 10 most recent rows by default; add a positive count to show more
(`tells 20`, `tells frodo 5`, `tells group 25`, `narrates 20`). Incoming NPC
tells are saved but excluded from player tell lists. Durable state survives
`/scripts reload` within a session; a fresh VM resets it.

## Room IDs

`room_id.luau` registers `Room.Info` and tracks the current room id from
`Room.Info.id` (MUME room number `[1..0x7fffffff]`; omitted when the room has
none or cannot be seen well enough). While a room id is known, it publishes an
ambient context annotation that attaches to non-blank committed server output
and user input lines:

```lua
{ kind = "mume.room_id", value = <room id> }
```

The annotation has no render payload and does not change line text. A room
change replaces the id; a `Room.Info` without an id clears it. `Core.Goodbye`
and transport disconnect clear it. Durable state in `mume_room_id_state`
survives `/scripts reload`, and a fresh load seeds from cached `Room.Info`.

## Output convention

`print(text)` does not add newlines automatically; include `\n` in every line
you want to display. End meaningful command output with a blank line
(`print("\n")`) so later transcript text does not butt directly against it.

`gmcp.null_keys(data)` returns an array of object keys whose JSON value was
explicitly `null`; those keys still read as `nil` in `data`, so delta merges
must use `gmcp.null_keys` when an explicit null means “clear this field”.
`gmcp.get_raw(module)` returns the latest raw payload.

GMCP registration is declarative and generation-owned. `gmcp.register` and
`gmcp.unregister` may be called at load time or at runtime; registering adds the
current script's desired module, and reloading removes or replaces that script's
desire. The host preserves baseline and other scripts' modules and advertises
the effective list with a full `Core.Supports.Set` message. `gmcp.on_ready`
observes the ready transition, `gmcp.is_ready()` queries the current connection,
and `gmcp.on_ready` runs immediately when GMCP is already ready. The built-in
protocol baseline advertises Core/Char/Room; MUME package scripts declare their
additional modules at load time via `gmcp.register` so the initial handshake
includes them.

## Shell dock and bindings

Lua globals can feed shell surfaces without changing Rust. User config at
`<app home>/config.toml` is a normal TOML document with `scripts`, runtime
shell settings, `[completion]`, `[notifications]`, `[diagnostics]`, and
`[play_logs]` settings; unknown sections/keys are ignored. Package manifests
such as `mume/halbarad-package.toml` may also provide runtime shell settings;
package settings overwrite shared user-config fields in
load order (last writer wins). `[dock]` owns the ordered `content1` through
`content4` rows and the `input` row. Each content row has `fill`, `base_style`,
`left`, `center`, `right`, and `hide_if_empty`. `base_style` is an ANSI SGR
prefix applied to the whole row; individual slots carry their own ANSI and must
cancel the base style when they need to. Top-level runtime settings are
`banner` (startup transcript text template), `compound_delimiter` (one
character, default `;`), `[shell_bindings]`, `[dock]`, and `[keymap]`.
`[completion]` accepts `ghost` (enable automatic inline ghost preview, default
`true`), `ghost_first_word_chars` (grapheme threshold for a fragment's first
word, default `2`), `ghost_nth_word_chars` (grapheme threshold for subsequent
words, default `0`; `0` also ghosts next-word completion after a trailing
space), `carousel` (enable automatic carousel display, default `true`), and
`carousel_chars` (grapheme threshold for automatic carousel display, default
`5`). Startup user limits `lines_transcript_memory` (maximum retained logical
transcript lines before terminal-width wrapping, default `100000`; lines longer
than 10,000 bytes are truncated) and `lines_replay_resize` (maximum newest
logical transcript lines replayed after a terminal resize, default `5000`; each
logical line may wrap into multiple terminal rows) are not package settings.
Zero disables resize replay, while transcript retention requires at least one
line. For completion thresholds zero is a real threshold, not a disable value;
use the boolean keys to disable automatic preview surfaces. Explicit Tab and
Shift-Tab completion always remains available.
The MUME package enables the MUME bindings and loads the GMCP provider and
sample scripts when the package is loaded:

```text
cargo run -- localhost:4242
/packages add-local mume as mume
```

Package script paths are resolved relative to the package root. Package
settings and scripts apply when the package is loaded; use `/scripts reload`
to replace an individual loaded script.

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
[notifications]
when = "background" # never | background | always
```

Notification policy is a startup-only user setting and cannot be overridden by
package manifests. `never` disables notifications; `always` ignores focus. Focus
is assumed until the terminal reports otherwise, so `background` delivers only
after a focus-loss
report; terminals that never report focus will not deliver background
notifications. Use `always` for those terminals. Policy skips are silent;
terminal write failures are logged and do not stop the shell. `notify` emits a
notification action whenever it is called, including while a script is loading.

`context.luau` publishes the active character for durable input-history scoping
through `context.set_character`/`context.clear_character`. It sets identity
from `Char.Name` (republishing its durable script state on a single-script
reload), and clears it on `Core.Goodbye` or an empty `Char.Name`. The engine
does not infer characters from GMCP. Profile scripts should call
`context.clear_character()` when they see an explicit logout/account-screen
signal the MUD actually provides, rather than guessing prompt text or treating a
transport disconnect as a character logout.

`room_chars.luau` registers `Room.Info`, `Room.Chars`, and `Group`, maintains
their state, and publishes:

A fresh load seeds the cached `Room.Info` snapshot and the stable self identity
(`id`/`type`) from cached `Group.Set`. Cached `Room.Chars.Set` and other group
entries are delta-stream baselines, not current snapshots, so they are not
replayed after a VM reset. While group state is partial after that seed,
labelled room characters are treated as group members until a live `Group.Set`
arrives.

It clears room occupants, group state, and the room id on `Core.Goodbye` and
transport disconnect. A `Room.Info` room change prunes unlabelled non-group
characters left from the previous room; labelled group members and same-room
unlabelled group members are retained.

- `mume_room_chars` — current room occupants; group members are hidden only when their entry has at least one `labels` value. Labels match `Group.label` (numeric labels are normalized, with `0` treated as unlabelled); unlabelled group entries fall back to exact name plus matching `mapid`. Target/fighting-target/hidden markers and exact-label `Nx` folding apply. `Room.Chars.Update` explicit JSON null fields clear the merged value. Unresolved numeric `fighting` ids render no fighting mark.

`shell_vars.luau` registers `Char.Name`, `Char.Vitals`, and `Comm.Channel`, and
publishes:

- `mume_app_title` — terminal title with threat, character, MUD, and vitals.
- `mume_char_status` — mood, position, and active conditions.
- `mume_char_critical` — urgent self conditions: `snared`, `bashed`, `blind`, `slept`, `wound`, `poison`, `hunger`, `thirst`. Health and position are separate. Empty when nothing is urgent.

It seeds cached `Char.Name` and `Char.Vitals` on a fresh load, clears cached character and vitals state on `Core.Goodbye` and transport disconnect, and clears channel-enable state on disconnect so channels are re-enabled after reconnecting.

`combat.luau` also seeds its fighting baseline from cached `Char.Vitals` on load. `trophy.luau` seeds the character name and XP checkpoint from cached `Char.Name` and `Char.Vitals` on a fresh load.

`combat.luau` publishes `mume_target_status` as `target: <name>`, or `target:` when empty. It keeps the unmodified target name in `base_target`: `t<N>` for N > 1 switches `target` to `<N>.<base_target>`, while `t1` restores bare `base_target` (for example, `t orc`, `t2` → `2.orc`, `t1` → `orc`). Setting a target with an explicit leading modifier such as `t 2.orc` strips that modifier into `base_target`, so `t1` still resolves to `orc`. If no target is set, command aliases send the bare command (`sh` → `shoot`, `k`/`2` → `kill`, `bs` → `backstab`, `xx` → `exa`, `vv` → `track`, `zz` → `pursue`). The `bash` alias (also `1`) sends `bash <target>` when a target is set and you are not fighting, and bare `bash` when no target is set or while fighting; explicit arguments such as `bash door` are preserved. `tk <name>` sets the target and immediately sends `kill <name>`; `tk` without arguments kills the current target (or bare `kill` when none is set). `tbs <name>` sets the target and backstabs it; `tbs` without arguments backstabs the current target (or bare `backstab` when none is set). Target shorthands are `tor` → `orc`, `ttr` → `troll`, `tan` → `animal`, `tsw` → `shadow`, `tma` → `man`, `twg` → `warg`, `tpl` → `plant`, `tsn` → `snake`, and `to`/`tt`/`tm` → `*orc*`/`*troll*`/`*man*` (literal asterisks, for player targets). `k2`, `k3`, and `k4` send `kill 2.<base_target>` through `kill 4.<base_target>`; `bs2`, `bs3`, and `bs4` send `backstab 2.<base_target>` through `backstab 4.<base_target>`; `x2`, `x3`, and `x4` send `exa 2.<base_target>` through `exa 4.<base_target>`. None of these change `target`; all report no target if none is set. It also notifies once when `Char.Vitals` transitions into fighting.

Notes:

- `script_banner("...")` sets the optional `[banner]` in the
  `Loaded: <path> [banner]` notice. It must be called while the script loads,
  must be a single line, and the last call wins. Empty text means no banner.
- `print` is display-only, does not append newlines, and does not feed triggers.
- Command aliases echo the expanded command with `> ` when the script changes it
  (including `1`, automatic `bash` target substitution, and aliases like
  `k`/`bs`). Literal `bash <args>` input is not echoed again because the shell
  already echoes it.
- These aliases do not send anything to the server unless a script calls `send`.
- Script load-time actions, including `send` and `notify`, execute normally when
  the script loads.
- `mume/halbarad-package.toml` loads all ten sample scripts and the MUME
  settings when the package is explicitly loaded; startup does not auto-load
  packages. A fresh VM clears the active character context until a script
  republishes it.

## Tests

The shipped MUME package and scripts are treated as product content covered by
`tests/mume_profile.rs`. When changing user-visible sample-script behavior,
update those integration assertions. Crate unit tests use generic fixtures and
must not depend on `mume/`.
