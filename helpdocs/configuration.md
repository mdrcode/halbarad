# Configuration

Halbarad reads a TOML configuration file. Unknown sections and keys are ignored;
invalid values for recognized keys fail configuration loading. At startup, a
missing or invalid config leaves the default configuration active and displays a
`config failed:` notice in the shell; `/config` can apply a corrected file.

## Loading configuration

Startup accepts an explicit config path:

```sh
halbarad --config profiles/mume.toml [endpoint]
```

A positional endpoint overrides `endpoint` from the config file. Startup
options are a convenience for the initial config and connection setup; a failed
startup connection leaves the shell running disconnected with a `connect
failed:` notice, and `/connect` can retry later. Halbarad does not yet
auto-discover a config file in the app home; pass one with `--config`.

At runtime:

| Command | Effect |
|---|---|
| `/config` | Show the currently loaded config path, or `no config loaded` |
| `/config <path>` | Apply the config file |
| `/scripts ...` | Load, reload, or list scripts in the current VM |

`/config <path>` applies shell configuration and replaces the VM and scripts
while preserving the current connection state. The config's `endpoint` is
ignored; `endpoint` is applied only during startup configuration.

Script paths in the config are resolved relative to the config file. A failed
config load leaves the previous configuration intact. Bare `/config` does not
reload anything.

## Top-level keys

```toml
endpoint = "localhost:4242"
scripts = ["scripts/target.luau", "scripts/shell_vars.luau"]

[gmcp]
modules = ["Core 1", "Char 1", "Room 1"]

[shell]
compound_delimiter = ";"
transcript_lines = 10000
resize_replay_lines = 5000

[shell.notifications]
when = "background"

[shell.bindings]
title = "${mume_app_title}"
```

- `endpoint` — default server endpoint. A CLI endpoint overrides it.
- `scripts` — ordered list of Luau script paths loaded by startup and `/config`.
- `[gmcp] modules` — baseline GMCP module specs advertised to the server. The
  default is `["Core 1", "Char 1", "Room 1"]`; script registrations are merged
  with this baseline. See [Scripting](scripting.md).

## `[shell]`

- `banner` — startup transcript text template.
- `compound_delimiter` — single character used to split compound input;
  default `;`. Fragments run in order. A lifecycle command that exits the
  session loop (`/config`, `/connect`, `/disconnect`, `/quit`) stops remaining
  fragments after output already queued by earlier fragments is sent.
- `transcript_lines` — maximum retained logical transcript lines before
  terminal-width wrapping; default `10000`. Individual lines longer than
  10,000 bytes are truncated. Transcript retention requires at least one line.
- `resize_replay_lines` — maximum newest logical transcript lines replayed into
  terminal scrollback after resize; default `5000`. Each logical line can wrap
  into multiple terminal rows. `0` disables history replay on resize.
- `completion_ghost` — enable automatic inline completion preview; default
  `true`.
- `completion_ghost_first_word_chars` — grapheme threshold for the first word;
  default `2`.
- `completion_ghost_nth_word_chars` — grapheme threshold for subsequent words;
  default `1`; `0` also ghosts next-word completion after a trailing space.
- `completion_carousel` — enable automatic completion carousel; default `true`.
- `completion_carousel_chars` — grapheme threshold for the carousel; default
  `5`.

For completion thresholds, `0` is a real threshold rather than a disable value;
use the boolean keys to disable automatic previews. Explicit Tab and Shift-Tab
completion remains available.

## `[shell.notifications]`

- `when = "background" | "always" | "never"`; default `"background"`.

`background` delivers notifications only after focus loss is reported by the
terminal; terminals that do not report focus will not deliver them, so use
`always` there. `never` disables notifications. Policy skips are silent.
`notify` calls from scripts go through the same notification policy whenever
they run. See [Scripting](scripting.md).

## `[shell.bindings]`

- `title` — window-title template. Only non-dock surfaces belong in bindings.

Templates may use `${endpoint}`, `${app_status}`, `${mode}`, `${prompt}`,
`${completion}`, and Lua globals exposed by scripts. Built-in names take
precedence; missing Lua globals render as empty strings.

## `[shell.dock]`

The live dock is composed of four content rows and one input row:

```toml
[shell.dock]
order = ["content1", "input", "content2", "content3", "content4"]

[shell.dock.content1]
fill = ""
left = "${prompt}"
right = "${completion}"

[shell.dock.content2]
fill = "─"
base_style = "\u001b[2m"
left = "${mume_char_status}"
right = "${app_status}"

[shell.dock.content3]
left = "${mume_target_status}"
right = "${mume_room_chars}"

[shell.dock.input]
leader = "> "
secret_leader = "* "
busy_leader = ["○ ", "◎ ", "○ "]
```

- `order` must contain exactly one `input` slot; content slots are
  `content1`–`content4`.
- Each content row accepts `fill` (empty or one single-cell character),
  `base_style` (ANSI SGR prefix), `left`, `center`, `right`, and
  `hide_if_empty`. Slots carrying their own ANSI styling must cancel `base_style`
  when needed. `hide_if_empty = true` omits a row whose fill and slots are
  empty.
- `[shell.dock.input]` accepts `leader` for normal input, `secret_leader` for
  masked input, and `busy_leader` as an array of animation frames shown in
  place of `leader` while waiting for the server. Leader strings are rendered
  verbatim; include any desired leading or trailing spacing in the strings
  themselves.

## `[shell.keys]`

Bindings override the compiled defaults by appearing first. Key specs are
case-insensitive and combine modifiers (`ctrl`/`control`, `alt`, `shift`) with
`-` or `+`; supported keys include single characters, `enter`/`return`, `tab`,
`backtab`, `esc`, `backspace`, `delete`, arrows, `home`, `end`, `pageup`/`pgup`,
`pagedown`/`pgdn`, `space`, and `f1`–`f12`.

```toml
[shell.keys]
"ctrl-l" = "toggle_help"
"alt-enter" = "submit"
```

Available actions include: `quit`, `submit`, `toggle_help`, `help_page_up`,
`help_page_down`, `move_home`, `move_end`, `move_left`, `move_right`, `move_up`,
`move_down`, `move_word_left`, `move_word_right`, the matching
`_selecting` variants, `history_previous`, `history_next`, `history_search`,
`tab`, `tab_previous`, `delete_word_left`, `delete_word_right`,
`delete_to_start`, `delete_to_end`, `undo`, `redo`, `insert_newline`,
`backspace`, `delete`, and `escape`.
