# Scripting

Halbarad scripts are written in [Luau](https://luau.org/). A script is a single
`.luau` file that can react to server output, define local aliases, run timers,
handle GMCP, and publish values for shell templates.

This guide covers the scripting basics. For complete working examples, see the
scripts in `mume/scripts/`.

## Loading scripts

The user config can declare user-wide startup scripts:

```toml
scripts = ["scripts/combat.luau", "scripts/shell_vars.luau"]
```

Script paths in the user config are resolved relative to the config file.
`/scripts load` paths are absolute or relative to the client process's working
directory. MUD-specific scripts belong to MUD packages rather than user config.

| Command | Effect |
|---|---|
| `/scripts` | List loaded scripts and their registration counts |
| `/scripts load <path>` | Load a new script; error if that path is already loaded |
| `/scripts reload <path>` | Replace a loaded script; a failed reload leaves the old script active |
| `/reset` | Clear the script VM without disconnecting |
| `/globals list` | List script-defined globals on one line |
| `/globals show <name>` | Pretty-print a global as JSON, truncated to fit a screen |
| `/globals export <name> <path>` | Write a global's full JSON value to a file |
| `/globals clear <name>` | Remove a script-defined global |

There is no per-script unload. `/reset` clears the whole VM without
disconnecting. Scripts listed in the user config load at startup; restart
Halbarad after changing the config. Scripts loaded with `/scripts load` are not
part of the startup script list.

## Packages

Installed scripts can also be managed as packages:

| Command | Effect |
|---|---|
| `/packages` | List installed packages and their load state |
| `/packages info <alias>` | Show source, commit, scripts, and local path/load state |
| `/packages add <https-git-url> [as <alias>]` | Fetch, validate, register, and load a Git package |
| `/packages add-local <path> [as <alias>]` | Register and load a local checkout |
| `/packages remove <alias>` | Remove the package from the registry; loaded scripts remain until `/reset` |
| `/packages check [alias]` | Check for remote updates without changing state |
| `/packages update [alias\|--all]` | Update packages and reload loaded entries; failed loads are reported without automatic rollback |
| `/packages load <alias>` | Load an installed package entry |
| `/packages reload <alias>` | Reload a loaded package entry |

Package-managed entries can be reloaded only through `/packages reload <alias>`;
their lifecycle is tied to the package rather than raw `/scripts` paths. Scripts
do not have a module system or `require`.

Installed packages are not loaded automatically at startup. After startup, load
an installed package explicitly with `/packages load <alias>`.

### Package troubleshooting

- Halbarad uses the system `git` executable from `PATH`; install Git there if
  package commands report it is missing.
- Halbarad does not store Git credentials or prompt for them. Configure your
  Git credential helper for private HTTPS repositories.
- If unable to add, you can try cloning the repo externally and referencing it
  via `/packages add-local <path>`. Quote paths containing ` as `:
  `/packages add-local "/path/as backup"`.
- Local packages load directly from their checkout. After editing, reload
  explicitly with `/packages reload <alias>`.
- `/packages remove <alias>` detaches the package identity from loaded scripts;
  run `/reset` to unload them.
- Failed remote operations preserve Git's bounded diagnostic output. Halbarad
  does not rewrite Git configuration or repair repositories automatically.

## A first script

```lua
-- A small greeting script.
script_banner("greet trigger; g <name> alias")

trigger_literal("You feel hungry", function()
    print("You should find some food.\n")
end)

alias_literal("g", function(matches)
    local name = table.concat(matches, " ")
    if name == "" then
        print("usage: g <name>\n")
        return
    end
    send("greet " .. name)
end)
```

When loaded, this script displays a banner in its lifecycle notice, watches
server lines for the literal text `You feel hungry`, and turns local input
`g Bob` into the outbound command `greet Bob`.

## Registrations and callbacks

| Function | Callback |
|---|---|
| `trigger_literal(pattern, fn)` | `fn(matches, line, out)` |
| `trigger_glob(pattern, fn)` | `fn(matches, line, out)` |
| `trigger(pattern, fn)` | `fn(matches, line, out)` — regular expression |
| `alias_literal(pattern, fn)` | `fn(matches, line, out)` |
| `alias_glob(pattern, fn)` | `fn(matches, line, out)` |
| `alias(pattern, fn)` | `fn(matches, line, out)` — regular expression |
| `after(ms, fn)` | `fn()` — one-shot timer |
| `every(ms, fn)` | `fn()` — repeating timer |
| `gmcp.receive(module, fn)` | `fn(data, raw)` |
| `gmcp.on_ready(fn)` | `fn()` |
| `connection.on_connect(fn)` | `fn()` — transport connected |
| `connection.on_disconnect(fn)` | `fn()` — transport closed or lost |

Triggers run for every matching registration in registration order. Literal
triggers match anywhere in the line; glob and regex triggers follow their
respective pattern rules. Regex capture groups are passed in `matches`; literal
and glob triggers do not create captures for triggers.

Aliases use the first matching registration in registration order. A literal
alias matches its pattern as a prefix followed by whitespace or end-of-line,
and passes the trailing whitespace-separated arguments in `matches`. Regex
aliases receive their capture groups in `matches`; glob aliases receive an
empty `matches` table.

```lua
alias_literal("t", function(matches)
    local name = table.concat(matches, " ")
    -- "t huge orc" -> matches = { "huge", "orc" }, name = "huge orc"
end)
```

Registrations belong to the script that created them. Reloading or unloading a
script removes its old registrations. A reloaded script's new registrations
append at the end of registration order, after scripts loaded or reloaded later.

### Changing output lines

Trigger callbacks receive `out`, which can rewrite the line being processed:

```lua
trigger_literal("You are poisoned.", function(_, _, out)
    out:replace("You feel sick.")
end)
```

`out` provides `gag()`, `replace(text)`, `append(text)`, `style(style)`,
`style_match(style)`, and `is_prompt()`. Prompt lines cannot be mutated. When
multiple triggers mutate the same line, rewrites use the last value and appends
accumulate.

`style` and `style_match` accept a table of styling attributes: `fg`/`bg`
(`default`, `#rrggbb`, color names such as `red`, or bright variants such as
`bright-red`) and booleans `bold`, `dim`, `italic`, `underline`, and `reverse`.
A style table with no attributes raises a script error.

## Host actions

| Function | Effect |
|---|---|
| `print(text)` | Write text locally without adding newlines; include `\n` where needed; does not feed triggers |
| `send(text)` | Submit a line to the server; does not run local aliases |
| `send_gmcp(text)` | Send a GMCP message to the server |
| `notify(message)` / `notify(title, message)` | Send a desktop notification at runtime |
| `script_banner(text)` | Set the one-line summary shown in load/reload notices |
| `completions.replace_hints(hints)` | Replace the session-scoped completion hints |
| `context.set_character(name)` | Set the active character for durable user context |
| `context.clear_character()` | Clear the active character, keeping the endpoint scope |
| `context.annotate(annotation)` | Publish or replace an ambient context annotation |
| `context.clear_annotation(kind)` | Remove an ambient context annotation by kind |

`print` replaces Luau's built-in `print` and accepts a single string. It writes
raw output: newlines are only inserted where `text` contains `\n`, and partial
lines stay in the live stream until a newline arrives or the session ends. An
empty string prints nothing; use `print("\n")` for a blank line.

`script_banner` may only be called while the script is loading. The last call
wins; an empty string clears the banner; multiline values raise a script error.

`notify` emits a notification action whenever it is called, including while a
script is loading.

### User context

Per-MUD profile scripts own the active character identity used for durable
input-history scoping:

```lua
gmcp.receive("Char.Name", function(data)
    if type(data) == "table" and type(data.name) == "string" then
        context.set_character(data.name)
    end
end)

gmcp.receive("Core.Goodbye", function()
    context.clear_character()
end)
```

`context.set_character(name)` trims the name and rejects blank or multiline
values. `context.clear_character()` switches back to the endpoint-only scope
while keeping the connection. Both actions are applied by the supervisor in
order with other engine actions; context changes clear and reload shell
history for the new scope.

Identity lifecycle belongs to scripts, not the engine: the client does not
infer characters from GMCP. Clear the character when logging out, returning to
an account/character-selection screen without disconnecting, or when the server
reports a character goodbye, using only signals the MUD actually provides.
Disconnect, connection loss, endpoint changes, and script VM resets also clear
the active character; scripts loaded into a fresh VM should republish identity
from authoritative state or leave it cleared.

Context keys define durable user-state scope: changing `context.set_character`
or `context.clear_character` clears/reloads scoped state such as input history.
Do not put transient location state in context keys.

### Context annotations

Ambient context annotations are broad metadata attached to future committed
transcript lines without changing user-context scope or resetting state:

```lua
context.annotate({ kind = "mume.room_id", value = 1234 })
context.clear_annotation("mume.room_id")
```

`context.annotate` accepts the same annotation table shape as `out:annotate`
(`kind`, optional `text`, `value`, and `render`). Each `kind` is keyed
independently: a new value replaces that kind, and a clear removes only that
kind. Ambient annotations attach to non-blank committed `ServerOutput` and
`UserInput` lines, before line-specific trigger annotations. They do not
attach to visually blank lines, prompts, secret input, script output, banners,
or client notices; blank lines are still committed, and line-specific trigger
annotations still apply to them.

Ambient annotations do not trigger context resets. Disconnect, session reset,
and VM reset clear them; scripts republish from durable/cached state as they
do for shell variables. A successful script reload replaces that script's
annotations, while a failed reload leaves the old script's annotations active.

### Completion hints

`completions.replace_hints` contributes temporary completion hints without
adding them to the learned completion corpus:

```lua
completions.replace_hints({
    { text = "hiddensla", commands = { "open", "close", "lock", "unlock" } },
    { text = "Ithilien" },
})
```

Each entry is a table with a string `text` and an optional `commands` array of
command words. Omitting `commands` (or passing an empty array) makes the hint
available in any command fragment; otherwise it applies only when the current
fragment's leading command word matches one of the listed aliases
(case-insensitive). Aliases are exact: include each abbreviation the MUD
accepts.

`completions.replace_hints({})` clears the session's hints. The latest call
replaces the whole snapshot; an identical replacement preserves active Tab and
carousel state. Hints are cleared on session reset/disconnect, but `/reset`,
`/scripts reload` and `/packages reload` do not currently clear an existing
snapshot; call `completions.replace_hints({})` when you need an explicit reset.
Malformed table shapes raise a script error; entries containing whitespace are
ignored with a warning, and entries containing the configured compound
delimiter are ignored by the shell with a warning. Hints are session memory
only: submitting a line that uses a hint still learns that token through normal
history completion.

Script load-time actions, including `send` and `notify`, execute normally when
the script loads.

## GMCP

Incoming GMCP data is available as decoded Lua values under the `gmcp` global:

```lua
gmcp.Char.Vitals.hp
gmcp.Room.Info.name
```

Module names are split on `.` into nested tables. Each module update replaces
that module's subtree; partial updates are not deep-merged automatically.

```lua
gmcp.on_ready(function()
    gmcp.register("Char.Vitals")
end)

gmcp.receive("Char.Vitals", function(data, raw)
    if data ~= nil then
        print("HP: " .. tostring(data.hp) .. "\n")
    end
end)

local raw = gmcp.get_raw("Char.Vitals")
```

`gmcp.register(module)` and `gmcp.unregister(module)` declare generation-owned
module desires and may be called at load time or runtime. The host combines the
built-in baseline with all script desires and advertises the effective list
with a full `Core.Supports.Set` whenever it changes. `gmcp.on_ready` runs
immediately if GMCP is already ready when the script loads; otherwise it runs on
the next GMCP-ready event. `gmcp.is_ready()` reports readiness for callbacks and
timers; payloads received while not ready are ignored. There is no
`gmcp.on_unready`; use `gmcp.is_ready()` in callbacks and timers.

## Connection hooks

Transport lifecycle is separate from GMCP readiness:

```lua
connection.is_connected()
connection.on_connect(function() print("connected\n") end)
connection.on_disconnect(function() print("disconnected\n") end)
```

`connection.is_connected()` reports whether the transport is currently open.
`connection.on_connect` fires once after a successful connect, before GMCP is
necessarily ready; if registered while already connected, it runs immediately.
`connection.on_disconnect` fires once after manual `/disconnect` or remote
server/transport loss, after GMCP state and the active character context have
been reset, so callbacks observe
`connection.is_connected() == false` and `gmcp.is_ready() == false`. Failed
connect attempts and `/quit` do not fire `on_disconnect`. Hooks belong to the
script generation and are removed on reload or VM replacement. `/reset` clears
the VM while preserving the current connection; `/disconnect` keeps the VM and
scripts while closing the transport.

## Globals and communication between scripts

All loaded scripts share one Luau VM, so globals are shared. Locals are private
to one script execution and reset when the script is reloaded.

- Use locals for callback implementation details and other scratch state that
  does not need to survive reload.
- Use globals for anything another script reads or anything that must survive
  `/scripts reload` within the same session.
- A script reload re-executes the file from scratch. Rebuild visible outputs
  from durable globals or cached GMCP data during load; do not rely on the next
  server event to restore them.
- `/reset` starts a fresh VM with no script globals. `/connect` and
  `/disconnect` keep the current VM and scripts; bare `/connect` reconnects to
  the fixed target. Use `/reset` to clear script state, or restart Halbarad to
  load changed config scripts.
- String, number, and boolean globals can be read by shell templates as
  `${name}` variables.

Use these naming conventions for shared globals:

| Global | Purpose |
|---|---|
| `mume_<script>_state` | Durable state owned by one script; validate a `version` field on load |
| `mume_<script>_api` | Interface published by one script and read by other scripts |
| `mume_<name>` | Shell-facing string, number, or boolean value |

Keep one owner per global: the owning script replaces its state or API, and
other scripts read it from the global when needed instead of caching references
across reloads. If a script needs to notify another script about changes, expose
a listener interface from the owner rather than storing callbacks in another
 script's private state.

## Inspecting globals

`/globals list` prints the names of script-defined globals on one row, sorted
alphabetically. Standard Lua globals and host API tables/functions (`print`,
`gmcp`, `connection`, and similar) are excluded from the listing.

`/globals show <name>` pretty-prints the current value as JSON prefixed with
`<name> = `. Output is limited to 20 JSON lines; when truncated it reports how
many lines were shown out of the total and the full serialized JSON byte size.
Non-truncated output reports the JSON byte size and line count. `/globals export
<name> <path>` writes the full pretty-printed JSON value plus a trailing newline
to `<path>`, resolved relative to the client process's working directory.
`show` and `export` can name any global, including host tables such as `gmcp`.
`/globals clear <name>` removes a script-defined global by setting it to `nil`;
standard Lua globals and host API globals are protected and report `clear
failed: cannot clear standard or host API global: <name>`. Missing or nil
globals report `global not found: <name>`.

JSON encoding maps strings, numbers, booleans, and tables directly. Tables with
contiguous integer keys `1..n` become arrays; other tables become objects with
keys stringified. Cycles become `"<cycle>"`, excessive nesting becomes
`"<max-depth>"`, non-finite numbers become strings, and non-JSON values use
placeholders such as `"<function>"`, `"<userdata>"`, `"<thread>"`, `"<buffer>"`,
 and `"<vector>"`. Serialization is capped at 10,000 values and 2 MiB of string
 data; `show` marks the cut with `"<truncated>"` and reports `serialization budget
 reached`, while `export` refuses the write with an error. Export also refuses
 to overwrite an existing file. When multiple Lua table keys stringify to the
 same JSON object key, `show` and `export` still write the JSON but emit a
 lossy-encoding warning. Globals are shown and exported without redaction; do
 not store secrets in script globals if you share screenshots or exports.

Scripts must not overwrite standard Lua globals or host API globals (`print`,
`gmcp`, `connection`, `completions`, `context`, and similar); doing so is
unsupported and undefined behavior.

## Runtime limits and errors

Scripts run in a sandbox without filesystem, network, process, or module-loading
APIs (`io`, `os`, `package`, `require`, and similar globals are unavailable).
Callbacks are synchronous and timers are driven by the client tick clock.

Runtime limits:

- VM memory is limited to 64 MiB.
- Script loading has a 1 second time limit; callbacks have a 100 ms time limit.
- At most 1,024 active timers can exist. A tick runs at most 256 timer
  callbacks within a 100 ms budget; remaining due timers are deferred.
- Mutated display lines are capped at 4,096 graphemes.
- Incoming GMCP JSON payloads are capped at 1 MiB and 64 levels of nesting.

A script error is reported without stopping the client or other scripts.
Actions already emitted by the callback remain in effect. Compile or load
errors do not partially register the failed script.
