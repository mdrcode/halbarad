# Configuration

Halbarad reads one user-wide TOML configuration file at `<app home>/config.toml`
(see [Files and directories](files-and-directories.md)). It is discovered and
loaded automatically at startup. Halbarad displays `Loaded: <path>` when the
config loads, or `No config found, using defaults...` when absent. Unknown
sections and keys are ignored. If the config exists but cannot be read or fails
TOML parsing or known-setting validation, Halbarad exits with a startup error
that names the config path and error instead of falling back to defaults. After
changing the config file, restart Halbarad to apply the changes.

## Loading configuration

Startup loads `<app home>/config.toml` automatically; Halbarad no longer takes a
config path on the command line:

```sh
halbarad [endpoint|preset]
```

The positional argument supplies either a raw server endpoint or the name of a
configured MUD preset. If it matches a preset name, the preset supplies the
endpoint and startup packages; otherwise it is treated as a raw endpoint. A
failed startup connection leaves the shell running disconnected with a
`connect failed:` notice, and `/connect` can retry the fixed target later.

If no target was supplied at startup, `/connect <endpoint|preset>` resolves its
argument the same way, auto-loads matching preset packages before connecting,
and fixes the target for the rest of the invocation. Once a target is fixed,
`/connect <target>` is an error; `/disconnect` and `/connect` (with no argument)
reconnect to the fixed target.

Configuration is loaded once at startup; there is no runtime config-reload
command. Script paths in the config are resolved relative to the config file.
See [Scripting](scripting.md) for `/scripts ...` management of loaded scripts.

## Top-level keys

```toml
scripts = ["scripts/combat.luau", "scripts/shell_vars.luau"]
lines_transcript_memory = 100000
lines_replay_resize = 5000
compound_delimiter = ";"
banner = "Halbarad shell\nConnection: ${endpoint}"

[completion]
ghost = true
ghost_first_word_chars = 2
ghost_nth_word_chars = 0
carousel = true
carousel_chars = 5

[notifications]
when = "background"

[shell_bindings]
title = "${app_status}"

[diagnostics]
enabled = true
retention_days = 30
retention_sessions = 512

[play_logs]
enabled = true
directory = "play-logs"
flush_interval_seconds = 5
```

- `scripts` — ordered list of user-wide Luau script paths loaded at startup.
  MUD-specific scripts belong to MUD packages.
- `lines_transcript_memory` — maximum retained logical transcript lines before
  terminal-width wrapping; default `100000`. Individual lines longer than
  10,000 bytes are truncated. Transcript retention requires at least one line.
- `lines_replay_resize` — maximum newest logical transcript lines replayed into
  terminal scrollback after resize; default `5000`. Each logical line can wrap
  into multiple terminal rows. `0` disables history replay on resize.
 - `compound_delimiter` — single character used to split compound input;
   default `;`. Fragments run in order. A lifecycle command that exits the
   session loop (`/connect`, `/disconnect`, `/quit`) stops remaining
   fragments after output already queued by earlier fragments is sent.
- Input fragments beginning with `/` must name a known slash command. An
  unknown command produces a warning notice and is not sent to the MUD.
- `banner` — startup transcript text template.
- There is no config GMCP baseline; the built-in protocol baseline and script
  registrations define advertised GMCP modules. See [Scripting](scripting.md).
- Raw endpoints may be supplied on the command line or to `/connect` before a
  target is fixed. Named MUD presets may supply an endpoint and package aliases.

## `[preset.<name>]`

MUD presets are named startup targets. The table key is the preset name:

```toml
[preset.mume]
endpoint = "mume.org:4242"
packages = ["mume"]
```

Run the preset by passing its name where the endpoint would normally go:

```sh
halbarad mume
```

When started without a target, `/connect mume` resolves the same preset.

- Preset names are matched case-insensitively.
- `endpoint` is required and must be a non-empty string.
- `packages` is an optional ordered list of installed package aliases to load
  automatically before connecting. Missing packages are reported as load
  errors and do not block the remaining packages or the connection attempt.
- Presets do not install, fetch, or update packages; `/reset` and later
  `/connect` reconnects do not re-run preset auto-loading.

## `[completion]`

Completion preview settings are startup-only user configuration and cannot be
overridden by packages.

- `ghost` — enable automatic inline completion preview; default `true`.
- `ghost_first_word_chars` — grapheme threshold for the first word; default
  `2`.
- `ghost_nth_word_chars` — grapheme threshold for subsequent words; default `0`;
  `0` also ghosts next-word completion after a trailing space.
- `carousel` — enable automatic completion carousel; default `true`.
- `carousel_chars` — grapheme threshold for the carousel; default `5`.

For completion thresholds, `0` is a real threshold rather than a disable value;
use `ghost` and `carousel` to disable automatic previews. Explicit Tab and
Shift-Tab completion remains available. With an empty composer or while
navigating history, Tab and Shift-Tab both recall older history entries.

## `[diagnostics]`

Diagnostics settings are startup-only user configuration and cannot be
overridden by packages.

- `enabled` — enable diagnostics writes (the session journaling database and
  diagnostic tracing log); default `true`. `false` disables runtime writes;
  existing diagnostics remain readable with `halbarad diagnostics`.
- `directory` — absolute path, or a path relative to the config file, for
  `halbarad-diagnostics.db` and `halbarad-diagnostics.log`; default uses the
  platform diagnostics directory.
- `max_queue_events` — bounded journal queue size; default `100000`. Overflow
  disables journaling for the session.
- `retention_days` — completed session retention age; default `30` days.
- `retention_sessions` — maximum retained completed sessions; default `512`.
- `prune_on_startup` — run background retention pruning after startup; default
  `true`.

Diagnostic log filtering is controlled by the `RUST_LOG` environment variable
using `tracing` `EnvFilter` directive syntax; the default is `halbarad=debug`.

## `[play_logs]`

Play logs settings are startup-only user configuration and cannot be
overridden by packages.

- `enabled` — enable play logs; default `true`. `false` disables play logs
  and resolves no play logs directory.
- `directory` — absolute path, or a path relative to the config file, for
  player-readable play logs; default uses the operating system Documents
  directory plus `/halbarad/logs`.
- `flush_interval_seconds` — maximum seconds between play log flushes; default
  `5`. Must be at least `1`. Records are buffered and flushed together; the
  log is also flushed on clean shutdown.

## `[notifications]`

- `when = "background" | "always" | "never"`; default `"background"`.

Notification policy is a startup-only user setting and cannot be overridden by
packages.

`background` delivers notifications only after focus loss is reported by the
terminal; terminals that do not report focus will not deliver them, so use
`always` there. `never` disables notifications. Policy skips are silent.
`notify` calls from scripts go through the same notification policy whenever
they run. See [Scripting](scripting.md).

## `[shell_bindings]`

- `title` — window-title template. Only non-dock surfaces belong in bindings.

Templates may use `${endpoint}`, `${app_status}`, `${mode}`, `${prompt}`,
`${completion}`, and Lua globals exposed by scripts. Built-in names take
precedence; missing Lua globals render as empty strings.

## `[dock]`

The live dock is composed of four content rows and one input row:

```toml
[dock]
order = ["content1", "input", "content2", "content3", "content4"]

[dock.content1]
fill = ""
left = "${prompt}"
right = "${completion}"

[dock.content2]
fill = "─"
base_style = "\u001b[2m"
left = "${mume_char_status}"
right = "${app_status}"

[dock.content3]
left = "${mume_target_status}"
right = "${mume_room_chars}"

[dock.input]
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
- `[dock.input]` accepts `leader` for normal input, `secret_leader` for
  masked input, and `busy_leader` as an array of animation frames shown in
  place of `leader` while waiting for the server. Leader strings are rendered
  verbatim; include any desired leading or trailing spacing in the strings
  themselves.

## `[keymap]`

Bindings override the compiled defaults by appearing first. Key specs are
case-insensitive and combine modifiers (`ctrl`/`control`, `alt`, `shift`) with
`-` or `+`; supported keys include single characters, `enter`/`return`, `tab`,
`backtab`, `esc`, `backspace`, `delete`, arrows, `home`, `end`, `pageup`/`pgup`,
`pagedown`/`pgdn`, `space`, and `f1`–`f12`.

```toml
[keymap]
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
