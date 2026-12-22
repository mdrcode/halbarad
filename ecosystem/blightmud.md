---
name: BlightMud
website: https://github.com/Blightmud/Blightmud
source: https://github.com/Blightmud/Blightmud
license: GPL-3.0
platforms: [Linux, macOS, "Windows (WSL)"]
implementation: Rust
scripting: Lua 5.4
interface: terminal
---

# BlightMud

## Research log

### 2026-12-17 — Initial scaffold

Seeded from the archived ecosystem survey in
[scripting-semantics-research.md](../plan/archive/scripting-semantics-research.md)
and
[scripting-ecosystem-compat.md](../plan/archive/scripting-ecosystem-compat.md).

- Rust terminal client and close architectural peer; native on Linux/macOS,
  Windows through WSL.
- Lua 5.4 via `mlua` (PUC Lua, not Luau). Scripts have the full standard library,
  filesystem, sockets, shell execution, and plugin git access; scripts are
  trusted, not sandboxed.
- Plugins are Git repositories cloned into the data directory with a `main.lua`
  entry point and an auto-load list; no manifest, dependency solver, or
  capability declaration.
- Regex uses Rust `regex` (no lookaround/backrefs) with case-insensitive,
  multiline, dot-all, swap-greed, and extended options.
- Triggers and aliases are implemented in Lua. All rules in all groups run using
  Lua table `pairs` iteration, so ordering is not defined; no priority or stop
  flag. Script callbacks have a 2-second `debug.sethook` timeout.
- Output triggers match the original line; `Line:replace` is last-writer-wins.
  Display gag and log skipping (`skip_log`) are separate flags.
- Protocol surface includes TLS, GMCP, MSDP, MCCP2, MSSP, NAWS, TTYPE, and
  CHARSET. UI includes tabs, status lines, split view, search, completion,
  screen-reader mode, optional TTS, and audio.
- Persistence uses RON files with separate session and disk stores.

**Source links:** [Lua API types](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/types/blightmud.d.lua),
[trigger.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/trigger.lua),
[alias.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/alias.lua),
[GMCP](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/gmcp.lua),
[store.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/store.rs).

### 2026-12-17 — Completion

Inspected `dev` at commit [`3acf350`](https://github.com/Blightmud/Blightmud/commit/3acf350900800db5e2f25c6037b72509c30ca1f3)
(2026-12-14) and dependency `rs-complete` 1.3.1
([`Cargo.toml`](https://github.com/Blightmud/Blightmud/blob/dev/Cargo.toml#L43)).

1. **Word completion vs. line completion — built-in word completion; scripted line completion**
   - Built-in completion is word-oriented: `rs-complete::CompletionTree::insert()` splits
     inserted text on whitespace into individual words, and `complete(line)` only examines
     the last whitespace-delimited word, returning candidates as the full input line plus
     the matched word's suffix ([completion_tree.rs](https://github.com/Blightmud/rs-complete/blob/dev/src/completion_tree.rs#L101-L190)).
     In BlightMud, Tab then replaces the entire prompt buffer with that full-line candidate
     and puts the cursor at the end ([command.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/ui/command.rs#L256-L286)).
   - Therefore the built-in tree does **not** store multi-word lines/phrases as completion
     units; it stores their individual words and only matches the final word. Completion
     always happens at the end of the buffer, not at the cursor, so it cannot complete an
     earlier word in the line.
   - Full-line completion is possible through the Lua callback API: the callback receives
     the entire prompt line and must return complete lines with the prefix included
     ([blight.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/blight.md#L109-L131),
     [blightmud.d.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/types/blightmud.d.lua#L452-L458)).
     Built-in commands are single-token strings in `resources/completions.txt`, so they are
     word-completed rather than line-completed.

2. **Matching semantics — strict prefix, not fuzzy**
   - The built-in tree uses a character trie with exact matching
     ([completion_tree.rs](https://github.com/Blightmud/rs-complete/blob/dev/src/completion_tree.rs#L274-L348)):
     case-sensitive prefix completion of the last word. No fuzzy, substring, typo-tolerant,
     or case-insensitive matching exists in the built-in path. Candidate lists are sorted
     ([completion_tree.rs](https://github.com/Blightmud/rs-complete/blob/dev/src/completion_tree.rs#L171-L190)).
   - BlightMud configures the tree with `CompletionTree::with_inclusions(&['/', '_'])` and
     `set_min_word_len(3)` ([command.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/ui/command.rs#L66-L67)):
     accepted word characters are alphanumeric plus `/` and `_`; punctuation terminates a
     word, and words shorter than 3 characters are not indexed.
   - Tab cycles through all candidates and then back to the original prompt text
     (`CompletionStepData::next` and docs example;
     [command.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/ui/command.rs#L20-L41),
     [blight.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/blight.md#L129-L142)).
     Empty prompt + Tab recalls the last command instead of completing; a 1-character
     prompt skips completion (the branch requires `buffer.len() > 1`)
     ([command.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/ui/command.rs#L256-L263)).
   - Scripts are not bound to this algorithm: a Lua callback can implement fuzzy or regex
     matching itself, since it returns arbitrary candidate strings. The built-in matcher
     will still append its prefix matches unless a callback returns `lock = true`.

3. **Built-in commands to add words/lines — none found**
   - No slash command or Lua method exposes insertion into the built-in completion tree;
     `/help` documents only `blight.on_complete` for custom completion
     ([blight.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/blight.md#L109-L151)),
     and the built-in command list contains no completion-management command
     ([completions.txt](https://github.com/Blightmud/Blightmud/blob/dev/resources/completions.txt)).
   - Seeding is implicit: at startup BlightMud inserts the built-in command list and saved
     server names into the tree ([command.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/ui/command.rs#L492-L502)),
     and every submitted prompt line is inserted into the tree automatically
     ([command.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/ui/command.rs#L122-L134)).
     Thus typing and submitting a command containing words of length >= 3 teaches those
     words to the session tree. The tree lives in the in-memory `CommandBuffer`, with no
     completion-store serialization visible in the startup code
     ([command.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/ui/command.rs#L53-L75))
     — inference from code: learned words are session-local, unlike saved history.

4. **Runtime script additions — yes, via callbacks**
   - `blight.on_complete(callback)` registers a Lua callback; callbacks run whenever the
     prompt completion list is refreshed, receive the current prompt string, and return a
     table of full completion lines or `nil`, optionally followed by a boolean `lock`
     ([blight.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/blight.rs#L320-L327),
     [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L609-L632)).
   - Multiple callbacks may be registered. Execution order is documented as undefined, the
     built-in completion runs after custom callbacks, custom results are sorted, all results
     are concatenated with duplicates removed preserving order, and `lock = true` suppresses
     subsequent additions including built-ins
     ([blight.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/blight.md#L123-L131),
     [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L613-L630),
     [completions.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/model/completions.rs)).
     Implementation caveat: callbacks are still invoked after a lock, and a later callback
     returning `false` can unlock ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L615-L629)).
   - Scripts can supply commands, words, full lines, or pattern-matched candidates at
     runtime, and `blight.ui("complete")` can trigger the same completion action as Tab
     ([bindings.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/bindings.md#L47-L65),
     [command.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/ui/command.rs#L470-L475)).
     Candidates are not inserted into the built-in tree; they are computed on demand.

5. **User-scripted “sub completers” — yes, dynamic callback providers**
   - The callback API is a custom completion provider, not just a static word list. The help
     example branches on the prompt prefix and returns a live `target_list` with `lock`
     ([blight.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/blight.md#L145-L151)).
     A callback can parse the full prompt and return different candidate sets for commands,
     arguments, or subcommands, including reading Lua/GMCP state at completion time.
   - Limits: the callback receives only one argument, the full prompt string — no token,
     cursor position, or structured context; it is synchronous and returns a flat list of
     complete lines. There is no separate hierarchical/sub-completer registration API and
     no popup/double-tab options list; Tab only cycles candidates. The public typedef and
     docs match the implementation
     ([blightmud.d.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/types/blightmud.d.lua#L452-L458),
     [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L609-L632)).
     The maintainer noted in PR review that the existing implementation originally worked
     on single-word completion and that the callback receives the whole line
     ([PR #338](https://github.com/Blightmud/Blightmud/pull/338)).

6. **User feedback — bugs, requests, and design tensions**
   - Initial request: issue [#3](https://github.com/Blightmud/Blightmud/issues/3) asked for
     Tab completion; the maintainer added predefined command completions plus words from
     user input (explicitly not MUD input) and wrote “Not sure what people prefer.”
   - Minimum-length bug/pain: issue [#182](https://github.com/Blightmud/Blightmud/issues/182)
     reported autocomplete only working for 5+ character words. Maintainer fixed this via
     `rs-complete` configurability and set the threshold to 3
     ([rs-complete #1](https://github.com/Blightmud/rs-complete/issues/1),
     [v2.3.0 release](https://github.com/Blightmud/Blightmud/releases/tag/v2.3.0)); the
     reporter suggested discovery via bare Tab and “type `/`, hit TAB, cycle through all
     `/commands`” and called the result “a big improvement”. Bare Tab still recalls the last
     command rather than listing candidates, and a one-character prompt does not complete
     ([command.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/ui/command.rs#L256-L263),
     [v5.5.0 release](https://github.com/Blightmud/Blightmud/releases/tag/v5.5.0)).
   - Custom completion request: issue [#335](https://github.com/Blightmud/Blightmud/issues/335)
     requested overriding default completion for commands, command arguments, and
     MUD-specific modes (e.g. Starmourn hacking); implemented in
     [PR #338](https://github.com/Blightmud/Blightmud/pull/338) / v3.3.0
     ([release](https://github.com/Blightmud/Blightmud/releases/tag/v3.3.0)). In review, a
     user confirmed the callback receives the whole prompt and said they preferred
     completing only unambiguous input or printing possible options when ambiguous; the
     current cycle-only behavior does not provide that menu ([PR #338 discussion](https://github.com/Blightmud/Blightmud/pull/338)).
   - Lock request: issue [#468](https://github.com/Blightmud/Blightmud/issues/468) asked for
     custom completions to prevent default suggestions from polluting results; implemented
     in [PR #469](https://github.com/Blightmud/Blightmud/pull/469) / v3.5.0
     ([release](https://github.com/Blightmud/Blightmud/releases/tag/v3.5.0)).
   - Unicode bug: issue [#522](https://github.com/Blightmud/Blightmud/issues/522) reported
     completions containing multibyte characters positioned the cursor by byte length
     instead of character length; fixed in [PR #523](https://github.com/Blightmud/Blightmud/pull/523)
     / v3.6.0 ([release](https://github.com/Blightmud/Blightmud/releases/tag/v3.6.0)); current
     test covers this ([command.rs test](https://github.com/Blightmud/Blightmud/blob/dev/src/ui/command.rs#L763-L775)).
   - Crash pain: issue [#662](https://github.com/Blightmud/Blightmud/issues/662) reported a
     panic in `rs-complete-1.3.0` (`completion_tree.rs:173`) when pasting large text; fixed
     by bumping the dependency ([PR #663](https://github.com/Blightmud/Blightmud/pull/663)).
   - Unimplemented menu expectation: a commenter on issue [#330](https://github.com/Blightmud/Blightmud/issues/330)
     said custom tab completion was needed for settings and that “Double-tab should show
     possible remaining options”; code has only single-candidate cycling, so this request
     remains unsupported ([command.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/ui/command.rs#L20-L41)).
   - Searching [GitHub Discussions](https://github.com/Blightmud/Blightmud/discussions?discussions_q=completion)
     and the web surfaced no completion-focused thread; feedback is concentrated in issues
     and PRs. Evidence is mostly requests/bugs plus the #182 positive reaction; no
     substantial praise thread found.

### 2026-12-21 — Scripting lifecycle

Inspected `dev` at commit [`9463dc7`](https://github.com/Blightmud/Blightmud/commit/9463dc735d6ce099701632c2a49a28f011be9398)
(2026-12-21), plus relevant upstream issues.

1. **Plugin discovery, loading, autoload**
   - Plugins live in `$DATA_DIR/plugins/<name>`; `plugin.get_all()` lists every
     subdirectory and loading only requires `<dir>/main.lua` — no manifest, dependency
     solver, or capability metadata ([functions.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/functions.rs#L11-L15),
     [functions.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/functions.rs#L129-L141),
     [functions.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/functions.rs#L155-L167)).
   - `plugin.load(name)` does not execute Lua immediately. It checks `main.lua` exists,
     sends `Event::LoadScript(path)`, and returns `(true, "")`; file reading, compilation,
     and execution happen later in the main event loop
     ([functions.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/functions.rs#L129-L141),
     [handler.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/handler.rs#L29-L39),
     [lib.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lib.rs#L523-L534)).
     A missing `main.lua` is the only synchronous failure (`(false, error)`).
   - Autoload is a persisted `HashSet<String>` serialized to
     `$DATA_DIR/autoload_plugins.ron`
     ([settings.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/settings.rs#L5-L15),
     [save.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/io/save.rs#L19-L27)).
     On every Lua-state creation, `on_state_created.lua` iterates `plugin.enabled()` and
     calls `plugin.load(p)` for each, printing loaded/failed
     ([on_state_created.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/on_state_created.lua#L1-L13),
     [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L244-L251)).
     Because the backing type is a Rust `HashSet`, autoload order is not deterministic
     [inference from type/iteration]
     ([handler.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/handler.rs#L73-L76)).
   - Startup ordering: `SessionBuilder::build` constructs the Lua state (running plugin
     autoload during state creation) before the event loop; config `.lua` files from
     `$CONFIG_DIR` are queued afterwards, and only when `-s/--script` was not supplied
     ([lib.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lib.rs#L282-L308),
     [session.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/session.rs#L282-L288),
     [main.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/main.rs#L37-L42)).
   - Installing via `plugin.add` only clones; it never edits `autoload_plugins.ron`.
     `plugin.enable`/`/enable_plugin` is needed for autoload, and `plugin.enable` silently
     ignores names that are not existing directories; `plugin.disable` just removes the
     autoload entry ([functions.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/functions.rs#L17-L68),
     [handler.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/handler.rs#L59-L72)).

2. **No unload API; shared VM, no per-plugin isolation**
   - No `unload` API or command exists in docs/source; the `plugin` surface is
     add/load/remove/update/enable/disable/enabled/get_all/dir only
     ([plugin.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/plugin.md#L8-L82),
     [blightmud.d.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/types/blightmud.d.lua#L924-L970)).
     There is one `Lua` state per session holding built-ins, user scripts, and all plugins;
     no per-plugin VM or environment
     ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L113-L118),
     [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L148-L260)).
   - Loading is plain `lua.load(content).set_name(path).exec()` into that shared state. The
     loaded file's directory is prepended to `package.path` only for the top-level chunk
     and restored afterward
     ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L459-L475),
     [script.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/script.md#L12-L27)).
     `require` at top level works, but `require` later from a callback/timer will not see
     the plugin directory, and `package.loaded` caches modules across loads, so identical
     module names collide between plugins
     ([issue #1059](https://github.com/Blightmud/Blightmud/issues/1059) open;
     [PR #1299](https://github.com/Blightmud/Blightmud/pull/1299) closed unmerged).
   - There is no single-plugin reload: `/load_plugin` on an already-loaded plugin
     re-executes `main.lua` in the same state, overwriting globals, keeping `require`d
     modules cached, and re-registering triggers/aliases/timers/listeners (duplicates).
     Issue [#935](https://github.com/Blightmud/Blightmud/issues/935) was exactly duplicate
     triggers caused by loading a script twice
     ([plugins.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/plugins.lua#L44-L56)).
     A `main.lua` that errors partway leaves earlier registrations in place; there is no
     rollback [inference from sequential execution].
   - The only environment-wide teardown is `script.reset()`
     ([script.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/script.md#L31-L37),
     [script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/script.rs#L20-L29)).
     It is an async event (`Event::ResetScript`); there is no built-in `/reload` command —
     the help's config-script example defines its own alias using
     `script.reset(); script.load(...)`
     ([config_scripts.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/config_scripts.md#L13-L18),
     [scripting.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/scripting.md#L5-L12)).
     `script.reset()` and `script.load()` queue events in call order, so the load runs in
     the fresh state; calling `script.load` inside `script.on_reset` also queues it after
     the reset (maintainer explanation in
     [#601](https://github.com/Blightmud/Blightmud/issues/601))
     ([lib.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lib.rs#L554-L565)).

3. **Cleanup: reset vs per-registration APIs**
   - `Event::ResetScript` invokes `script.on_reset` callbacks in the old state, builds a
     new default Lua state (reloading built-ins and re-running `on_state_created`, which
     queues enabled plugins again), then sends `TimerEvent::Clear(true)`
     ([lib.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lib.rs#L554-L565),
     [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L263-L293)).
     The only Lua-side state carried into the new state is the session `store` userdata
     (plus host-side writer/dimensions/TTS/reader settings and the shared TabSet ref).
     Old globals, `package.loaded`, triggers, aliases, timers, hooks, bindings, and
     `on_reset` listeners disappear with the old state.
   - Manual cleanup APIs exist for triggers (`trigger.remove(id)`, `trigger.clear()`,
     group remove/clear; `add` returns an object with `id`), aliases (`alias.remove(id)`,
     `alias.clear()`, groups), timers (`timer.remove(id)`, `timer.clear()`, finite timers
     auto-drop after their last run), and bindings (`blight.unbind(cmd)`)
     ([trigger.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/trigger.lua#L216-L255),
     [alias.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/alias.lua#L171-L210),
     [timers.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/timers.md#L24-L53),
     [blight.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/blight.rs#L192-L208)).
     `timer.clear()` sends `Clear(false)` (user timers only); reset sends `Clear(true)`,
     also clearing core jobs
     ([timer.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/timer.rs#L73-L79),
     [src/timer.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/timer.rs#L56-L61),
     [lib.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lib.rs#L565)).
     Bindings gotcha: `blight.bind` lowercases the command key (with special `alt-`
     handling), while `blight.unbind` writes the key as given, so cleanup must match case
     ([blight.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/blight.rs#L192-L207)).
   - One-way listener registries with **no remove/clear API** — cleared only by reset or
     process exit — are `mud.add_output_listener`, `mud.add_input_listener`,
     `mud.on_connect`, `mud.on_disconnect`, `mud.on_connect_failed`,
     `prompt.add_prompt_listener`, `blight.on_quit`, `blight.on_complete`,
     `blight.on_dimensions_change`, `core.on_protocol_enabled`,
     `core.on_protocol_disabled`, `core.subneg_recv`, `timer.on_tick`, `fs.monitor`, and
     `script.on_reset`
     ([mud.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/mud.rs#L28-L43),
     [mud.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/mud.rs#L112-L127),
     [prompt.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/prompt.rs#L41-L48),
     [blight.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/blight.rs#L314-L335),
     [core.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/core.rs#L52-L75),
     [timer.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/timer.rs#L88-L99),
     [fs.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/fs.rs#L14-L21),
     [script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/script.rs#L25-L29)).
     Re-running a script that calls these appends duplicates; there is no per-plugin
     attribution or removal. `script.on_reset` is a pre-reset hook only; `blight.on_quit`
     fires once at process shutdown, not on reset
     ([lib.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lib.rs#L651-L657)).
   - `plugin.disable`/`plugin.remove` do **not** unload or detach anything already
     loaded. `disable` only edits the autoload set; `remove` removes the autoload entry
     *before* deleting the directory, and `remove_dir_all(...).expect(...)` can panic on a
     filesystem failure
     ([handler.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/handler.rs#L40-L49),
     [functions.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/functions.rs#L143-L153)).
     A removed/disabled plugin's existing triggers, aliases, timers, callbacks, and globals
     keep running until reset/restart (callbacks that read its deleted files can fail);
     after reset it is simply absent from the autoload list. `remove` rejects names
     containing `..`, while `load` and `dir` show no validation before path join
     ([functions.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/functions.rs#L129-L153),
     [handler.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/handler.rs#L77-L83))
     — [inference] `plugin.load("../...")` can escape the plugin directory.
   - `fs.monitor` is a leak across reset: OS watches live in the long-lived `FSMonitor`
     outside the Lua state and `ResetScript` never unwatches them; the new state's
     `FS_LISTENERS` table is empty, so old watches still emit events but invoke no
     callbacks (re-monitoring the same path may duplicate or error)
     ([fs_monitor.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/io/fs_monitor.rs#L21-L36),
     [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L295-L307),
     [lib.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lib.rs#L600-L616),
     [lib.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lib.rs#L554-L565)).
     [inference] duplicate-watch error behavior is untested here.
   - `script.on_reset` callbacks iterate via `pairs` (order unspecified), and an error in
     one aborts remaining `on_reset` callbacks; `exec_lua` catches the error, so the reset
     still proceeds ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L263-L272),
     [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L321-L327)).

4. **Session/disk stores and persistence**
   - `store.session_write/read`: in-memory `HashMap<String,String>` in `Store` userdata;
     documented to survive `script.reset()` but not BlightMud restart, and reset passes the
     existing `store` userdata to the new Lua state
     ([store.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/store.rs#L12-L45),
     [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L274-L293),
     [storage.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/storage.md#L3-L34)).
     It is a single global key space shared by all plugins/scripts; built-ins use keys such
     as `__gmcp_ready`/`__gmcp_recv_cache`
     ([gmcp.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/gmcp.lua#L3-L10)).
   - `store.disk_write/read`: global string→string `HashMap` persisted as RON at
     `$DATA_DIR/store/data.ron` (`relative_path` `store/data.ron`, rooted at `DATA_DIR`).
     Each `disk_write` loads the whole file, inserts, and saves; `disk_read` reloads from
     disk on every call
     ([store.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/store.rs#L6-L10),
     [store.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/store.rs#L46-L58),
     [save.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/io/save.rs#L19-L27)).
     No delete/namespace API exists; data survives resets and restarts and is not cleaned by
     plugin disable/remove
     ([storage.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/storage.md#L38-L60)).
     Cross-plugin key collisions are possible [inference from single map].
   - No dedicated test was found asserting session-store survival through
     `LuaScript::reset`; the behavior is documented and the reset code explicitly carries
     `store` over — [inference] treated as intended contract
     ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L274-L293)).

5. **Error behavior during load/unload**
   - All Lua execution goes through `exec_lua`, which catches errors, emits
     `[Lua] Script error:` plus indented stack lines as `Event::Error`, and sends
     `Event::LuaError` (only acted upon in integration tests, which quit with the error);
     normal runtime continues
     ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L321-L327),
     [util.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/util.rs#L4-L14),
     [lib.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lib.rs#L546-L553)).
   - `load_script`: file open/read errors return `Err` and `Event::LoadScript` prints
     `Failed to load file: …`; Lua syntax/runtime errors are swallowed by `exec_lua`, so
     `load_script` still returns `Ok(())` and `Event::LoadScript` prints
     `Loaded script: <path>`. `plugin.load` has already returned `(true, "")`, and
     `on_state_created`'s failure branch only covers `plugin.load`'s missing-file error, not
     Lua errors in `main.lua`
     ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L459-L475),
     [lib.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lib.rs#L523-L534),
     [on_state_created.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/on_state_created.lua#L1-L13)).
     [inference] the UI can show both a stack trace and a "Loaded script" success line for a
     failed plugin.
   - Errors inside listener loops abort remaining callbacks for that event because loops
     propagate with `?` (output, input, prompt, connect/disconnect/failed, on_quit,
     on_reset) ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L263-L272),
     [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L360-L398),
     [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L400-L411),
     [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L485-L528)).
     Specifically, `on_mud_input` sets `line.flags.matched = true` whenever `exec_lua`
     returns `None`, so a throwing input listener suppresses the line [inference from code]
     ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs#L378-L398)).
   - There is no unload hook, so removal failures are only filesystem/autoload-save errors
     and never affect or tear down loaded Lua code.

6. **Git plugin behavior and command gaps**
   - `/add_plugin <url|path>` calls `plugin.add(path, true)`; cloning runs on a background
     thread via git2 into `$DATA_DIR/plugins/<last path segment>`, local paths supported
     (`CloneLocal::Auto`), emitting `Event::Info`/`Event::Error` asynchronously
     (`Downloading plugin…`, `Plugin already exists`, git errors). With submodules enabled
     it initializes/updates one layer of submodules
     ([plugins.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/plugins.lua#L16-L24),
     [functions.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/functions.rs#L17-L67),
     [functions.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/functions.rs#L168-L189)).
     `plugin.add` requires an explicit boolean second argument in Lua
     ([handler.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/handler.rs#L23-L28),
     [plugin.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/plugin.md#L26-L30)).
   - `plugin.update(name)` (background thread) fetches `master` and `main` from `origin`,
     chooses `origin/master` else `origin/main`, hard-resets to that commit, then updates
     submodules with `should_initialize=false` (uninitialized submodules skipped, as docs
     warn) ([functions.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/functions.rs#L70-L127),
     [plugin_developer.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/plugin_developer.md#L28-L30),
     [plugin.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/plugin.md#L53-L58)).
     Branch is hardcoded to `master`/`main` (open request
     [#1037](https://github.com/Blightmud/Blightmud/issues/1037)) and the hard reset discards
     local modifications ([functions.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/functions.rs#L86-L88)).
   - Help lists `/update_plugin <name>` but `plugins.lua` only defines `/update_plugins`
     (loops all installed plugins); no `/update_plugin` alias exists in source, only the
     `plugin.update(name)` Lua API — a doc/implementation gap
     ([plugin.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/plugin.md#L8-L15),
     [plugins.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/plugins.lua#L74-L79),
     [handler.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/handler.rs#L53-L58)).
   - `/load_plugin` prints `[plugin] Loading: …` then reports only the synchronous
     `plugin.load` result; `/remove_plugin` prints Removed/Failed;
     `/enable_plugin`/`/disable_plugin` print nothing on success
     ([plugins.lua](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/plugins.lua#L26-L72)).
     Add/update do not reload code already in memory; updated files take effect on next
     full reset/restart or on a manual `/load_plugin`, which duplicates registrations
     rather than replacing them [inference from shared-state loading].
   - `/help <plugin>` renders `$DATA_DIR/plugins/<name>/README.md` when present, matching
     the plugin developer docs
     ([help_handler.rs](https://github.com/Blightmud/Blightmud/blob/dev/src/ui/help_handler.rs#L58-L60),
     [plugin_developer.md](https://github.com/Blightmud/Blightmud/blob/dev/resources/help/plugin_developer.md#L19-L22)).

**Dead ends / follow-ups**
- No upstream plugin unload/reload mechanism exists as of `9463dc7`: docs, Lua type
  definitions, and Rust source contain no `unload` identifier or per-plugin teardown hook.
- Open gap [#1059](https://github.com/Blightmud/Blightmud/issues/1059) (shared
  `require`/`package` namespace) remains; [PR #1299](https://github.com/Blightmud/Blightmud/pull/1299)
  closed unmerged.
- [inference] hazards worth testing: session-store survival through reset (no direct test
  found), race between queued timer events and reset's `TimerEvent::Clear(true)`,
  duplicate `fs.monitor` watches after reset, and path traversal via `plugin.load`/`plugin.dir`.

### 2026-12-21 — Deferred scripting follow-ups

Inspected `dev` at commit [`9463dc7`](https://github.com/Blightmud/Blightmud/commit/9463dc735d6ce099701632c2a49a28f011be9398)
(2026-12-21, same commit as the scripting-lifecycle entry above; `Cargo.lock` pins
`mlua` 0.12.2 and `regex` 1.13.2). Completion mechanics and lifecycle are already
covered in the `2026-12-17 — Completion` and `2026-12-21 — Scripting lifecycle`
entries; this entry fills gaps for B-058, B-059, B-060, B-062, B-064, and B-096.

1. **B-058 package management, trust, capabilities**
   - What BlightMud has: Git-backed plugins only. The docs call it a "rudimentary"
     system "all based off of git"; the `plugin` surface is nine functions
     (`add`, `load`, `remove`, `get_all`, `update`, `enable`, `disable`, `enabled`,
     `dir`) ([plugin.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/plugin.md#L3-L4),
     [blightmud.d.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/types/blightmud.d.lua#L923-L970)).
     `plugin.add` clones a URL/path into `$DATA_DIR/plugins/<last path segment>`,
     optionally updating one layer of submodules; `update` fetches hardcoded
     `master`/`main`, prefers `origin/master`, then hard-resets and updates
     submodules; `remove` deletes the directory
     ([functions.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/plugin/functions.rs#L17-L68),
     [functions.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/plugin/functions.rs#L70-L127),
     [functions.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/plugin/functions.rs#L143-L153)).
     Plugin structure is only `main.lua` plus local `require`/`script.load`
     ([plugin_developer.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/plugin_developer.md#L5-L11)).
   - Absent: no manifest, version/commit pinning, dependency solver, repository
     allowlist/policy, signatures, trust store, or install provenance. `plugin.update`
     always follows the branch tip and hard-resets local changes (open request
     [#1037](https://github.com/Blightmud/Blightmud/issues/1037) is already noted in
     the scripting-lifecycle entry). No capability declarations, default-deny
     permissions, per-package environment, or sandbox: every plugin/script runs in
     one shared Lua state (lifecycle entry §2) created with
     `Lua::unsafe_new()` ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L148-L164)),
     which loads `StdLib::ALL` (`unsafe_new` loads all standard libraries and permits
     C modules, including `io`, `os`, `package.loadlib`, `debug`
     [docs.rs](https://docs.rs/mlua/0.12.2/mlua/struct.Lua.html#method.unsafe_new)).
     Host APIs also expose unrestricted shell execution via
     `core.exec` ([core.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/core.rs#L90-L110),
     [core.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/core.md#L79-L91)),
     outbound TCP via `socket.connect`
     ([socket.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/socket.md#L11-L28)),
     filesystem watching plus the stdlib `io` docs reference
     ([fs.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/fs.md#L1-L4)),
     data/config paths
     ([blight.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/blight.rs#L308-L313)),
     and the global disk store (lifecycle entry §4). Docs/source searches for
     manifest/dependency/permission/capability/signature/trust/sandbox concepts
     return nothing in the plugin implementation; trust is simply "run whatever Git
     URL the user installs".
   - Gotchas: `remove_plugin` rejects names containing `..`, but `update_plugin`
     joins the supplied name directly onto the plugin directory and, if the path is
     a directory, uses `Repository::discover` + hard reset; `plugin.dir(name)` also
     joins without validation
     ([functions.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/plugin/functions.rs#L74-L90),
     [functions.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/plugin/functions.rs#L143-L153),
     [handler.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/plugin/handler.rs#L77-L83)).
     [inference] A `..` name in `plugin.update` could discover an enclosing Git
     repository and hard-reset it; worth testing. Plugin directory name comes from
     the URL's last `/`-delimited segment with no sanitisation
     ([functions.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/plugin/functions.rs#L17-L23)).

2. **B-059 portability tests and PUC Lua oracle**
   - What BlightMud has: PUC Lua 5.4, vendored. `Cargo.toml` enables `mlua`
     `lua54`, `vendored`, `send`, `macros`
     ([Cargo.toml](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/Cargo.toml#L31));
     the locked `lua-src` 551.0.2 crate bundles Lua 5.1.5–5.5.1 and its
     `lua-5.4.9/lua.h` reports 5.4.9, selected by the `lua54` feature
     ([Cargo.lock](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/Cargo.lock#L1920-L1927),
     [lua-5.4.9/lua.h](https://docs.rs/crate/lua-src/551.0.2/source/lua-5.4.9/lua.h)).
     No LuaJIT or Luau feature is enabled. Script tests are headless in-process
     integration runs (`RuntimeConfig` with `script = Some(path)`), asserting from
     Lua and quitting through `LuaError` only in integration-test mode
     ([lua_tests.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/tests/lua_tests.rs#L6-L13),
     [lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L546-L553)).
     Tests cover triggers, scripts, regex smoke cases, timers, tasks, tabs, and
     connection behavior; CI runs `cargo test` on Ubuntu/macOS across Rust
     stable/beta/nightly and checks `resources/lua` formatting with StyLua
     ([rust.yml](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/.github/workflows/rust.yml#L14-L62),
     [fmt.yml](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/.github/workflows/fmt.yml#L41-L49),
     [regex_smoke_tests.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/tests/regex_smoke_tests.lua)).
   - Absent: no Lua 5.1 interpreter/oracle, no differential harness comparing
     BlightMud against standalone PUC Lua, no fixture-based translation/portability
     verification, and no portability report. Because the runtime *is* PUC Lua
     5.4.9, BlightMud is a potential 5.4 oracle, not a 5.1 oracle. Built-in resource
     scripts already rely on Lua 5.3+ semantics: `ttype.lua` uses bitwise `&`/`~`
     operators, and `lua_command.lua` documents itself as "lua 5.3 friendly"
     ([ttype.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/ttype.lua#L41),
     [ttype.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/ttype.lua#L110-L122),
     [lua_command.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/lua_command.lua#L1-L2)),
     so they would fail on a 5.1 oracle (which also lacks the `utf8` library,
     integer subtype, `goto`, etc.). Scripts/plugins can also depend on the full C
     stdlib and `debug` (see B-058), which limits cross-host portability beyond just
     Lua syntax.

3. **B-060 matcher prefilters and multi-pattern optimization**
   - What BlightMud does: trigger and alias matching is a Lua loop over rules, not
     a batched engine. Each rule compiles its own Rust `regex::Regex` via
     `RegexBuilder` with fixed options at creation
     ([model/regex.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/model/regex.rs#L21-L34),
     [lua/regex.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/regex.rs#L5-L21)).
     `Trigger:check_line` filters by `enabled` and prompt flag, converts the line
     through `line:line()` or `line:raw()`, then calls `self.regex:match(str)`
     ([trigger.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/trigger.lua#L58-L92)).
     `regex:match` calls `captures`, allocating a Lua string for the full match and
     every capture group, with unmatched optional groups becoming `""`
     ([lua/regex.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/regex.rs#L57-L79));
     `line:line()` also allocates a fresh `String` per call
     ([line.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/line.rs#L24-L29)).
     Groups are id-keyed Lua tables iterated with `pairs`, with pending
     insert/remove deferred while a group is busy
     ([trigger.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/trigger.lua#L169-L193)).
   - Absent: no literal/first-byte index, no cross-rule Aho-Corasick, `memchr`,
     `RegexSet`, or `regex-automata` multi-pattern matching, and no matcher
     benchmarks (`benches/` or Criterion absent). `Cargo.lock` contains
     `aho-corasick` 1.1.3 and `memchr` 2.7.4 only as transitive dependencies of
     `regex` 1.13.2
     ([Cargo.lock](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/Cargo.lock#L21-L27),
     [Cargo.lock](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/Cargo.lock#L2983-L3009));
     each regex gets only the `regex` crate's own internal literal/branch
     optimizations. A Lua `regex:test` exists but trigger/alias matching always uses
     `match`, even when no captures are needed
     ([lua/regex.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/regex.rs#L57-L65)).
   - Gotchas: per-line cost is O(enabled rules × (Lua string copy + capture table
     allocation + regex search)); `pairs` iteration over sparse id keys also makes
     ordering unstable and precludes simple ordered dispatch. The initial-scaffold
     entry already notes all rules/groups run without priority or stop; any prefilter
     would have to preserve that all-match behavior (and, for triggers, per-trigger
     `gag`/`matched` side effects and `count` decrements).

4. **B-062 Lua-free alias fast path**
   - What BlightMud has: callback-only aliases. `alias.add(regex, callback)` and
     `Alias.new(regex, callback)` accept a pattern/Regex and a Lua function; the
     `Alias` object exposes only `regex`, `callback`, `enabled`, and `id`; docs and
     type definitions contain no replacement-string/template form
     ([alias.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/alias.lua#L15-L36),
     [aliases.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/aliases.md#L7-L15),
     [blightmud.d.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/types/blightmud.d.lua#L1278-L1336)).
     Input flows `ServerInput` → `script.on_mud_input` → the `alias.lua` input
     listener, which iterates every alias in every system/user group with `pairs`,
     runs every matching callback (no first-match stop), sets `line:matched(true)`,
     and wraps each callback in a 2-second `debug.sethook` watchdog
     ([event.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/event.rs#L243-L267),
     [alias.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/alias.lua#L51-L69),
     [alias.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/alias.lua#L134-L148),
     [alias.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/alias.lua#L212-L220)).
     A matched input line skips the default server send unless a callback resends;
     an input-listener error also marks the line matched (already noted in lifecycle
     entry §5).
   - Absent: fixed-text alias expansion does not exist, so there is no Lua-free path
     or text-expansion API to optimize. If expansion is ever added, the current
     semantics differ from a first-match fast path: rules live in an unordered
     id-keyed map iterated with `pairs` and *all* matching aliases run. Preserving
     registration order, first-match semantics, captures, and Lua-backed aliases
     would require changing storage/iteration and the all-match behavior.
   - Gotcha: attempt at per-alias auto-removal count is dead/broken code:
     `Alias` defines no `count` field, while `AliasGroup:check_line` tests
     `alias.count == 0` and then calls `self:remove(alias)` with the alias object
     instead of its id
     ([alias.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/alias.lua#L15-L36),
     [alias.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/alias.lua#L134-L148)).
     [inference] There is no per-alias match budget or counter, unlike triggers.

5. **B-064 observability (timing, match counters, REPL/eval)**
   - What BlightMud has: `/lua <code>` is the only user-facing eval/REPL-like
     surface. It is an alias defined in `lua_command.lua` (ported from Mudlet's
     `debugtools.lua`): it tries `load("return " .. code)` first, falls back to
     `load(code)`, pretty-prints non-empty results with a `prettywrite` helper via
     `blight.output`, and prints usage for bare `/lua`
     ([lua_command.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/lua_command.lua#L1-L2),
     [lua_command.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/lua_command.lua#L170-L198)).
     It evaluates in the live shared Lua state, so global mutations persist and
     errors go through the normal alias callback/error path; there is no dedicated
     REPL prompt, multiline continuation, or eval history.
     `LuaScript::eval` and `Event::EvalScript` exist, and `RuntimeConfig.eval` is
     consumed by `handle_config`, but no CLI option sets it — `main.rs` options have
     no `--eval`, and tests set `rt.eval` directly
     ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L477-L483),
     [lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L237-L239),
     [lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L535-L545),
     [main.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/main.rs#L24-L63),
     [tests/common/mod.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/tests/common/mod.rs#L24-L34)).
     Timing/match telemetry is only the trigger/alias watchdog: `core.time()` millis
     compared inside a `debug.sethook` firing every 500 instructions, aborting after
     2 s
     ([trigger.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/trigger.lua#L82-L90),
     [alias.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/alias.lua#L59-L67),
     [core.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/core.rs#L111-L113)).
   - Absent: no per-script/per-rule timing, no profiling hooks, no incrementing
     trigger match counters, no error counters/quarantine, and no script-attributed
     logging. Trigger `count` is only a remaining-fires budget decremented per hit
     and auto-removing the trigger at zero, readable on the trigger object; there
     is no cumulative hit count
     ([trigger.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/trigger.lua#L27),
     [trigger.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/trigger.lua#L78-L80),
     [trigger.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/trigger.lua#L176-L183)).
     Scripts share one VM, so errors/stack traces only identify the chunk name
     (loaded file path) set by `load_script`; `output_stack_trace` prints
     `[Lua] Script error:` plus indented lines and `Event::LuaError` only acts in
     integration tests (see lifecycle entry §5). Session logging (`/start_log`) is
     transcript text, and `blight.debug()` (undocumented in help/types) only writes
     `log::debug!` to `$DATA_DIR/logs/log*.txt`, managed by Rust `log`/`simple-logging`
     and `-V` verbosity, with no script/timing metadata
     ([blight.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/blight.rs#L222-L225),
     [lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L114-L135)).
   - Gotchas: the `debug.sethook` watchdog is global state in the shared VM and is
     cleared only *after* `self.callback(...)` returns; if a trigger/alias callback
     raises, that clearing line is skipped, leaving a stale hook closure that can
     abort later unrelated Lua execution once its 2 s deadline passes [inference].
     The hook also cannot interrupt blocking host calls such as `core.exec`, since it
     only runs between Lua instructions.

6. **B-096 scripted completion providers / slash-command completion sources**
   - The `2026-12-17 — Completion` entry already covers `blight.on_complete`,
     word vs. line completion, lock behavior, and the cycle-only UI; the gaps
     relevant to a provider/source model are:
   - **No timeout on completion callbacks.** `LuaScript::tab_complete` invokes
     callbacks through `exec_lua` with no `debug.sethook` watchdog (unlike
     triggers/aliases). The input thread calls it while holding the Lua script
     mutex, and the main event loop also locks that mutex for server/Lua events, so
     an infinite-loop callback would freeze input and stall the session
     [inference from locking]
     ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L609-L635),
     [command.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/ui/command.rs#L256-L290)).
   - **Error and lock behavior.** Callback errors propagate through `?`, aborting
     remaining custom callbacks; `exec_lua` prints the trace, `tab_complete`
     returns `None` → `Completions::default()` (empty, unlocked), and
     `command.rs` still merges/runs the built-in completion tree. So built-ins
     remain a fallback, but a lock set by an earlier callback is discarded when a
     later callback errors, and remaining callbacks are skipped.
   - **Ordering is FIFO in practice.** Despite the help saying execution order is
     undefined, `blight.on_complete` appends at `raw_len() + 1` and `tab_complete`
     iterates via `sequence_values`, so callbacks run in registration order;
     `Completions::merge` takes the last callback's lock value, so a later `false`
     can unlock (already flagged in the completion entry) and
     `add_all`/`merge` are the only lock consumers
     ([blight.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/blight.rs#L319-L326),
     [completions.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/model/completions.rs#L7-L28)).
   - **Slash-command source gap.** Built-in slash commands are seeded only from the
     static `resources/completions.txt` via `CompletionTree::insert` (and `with_inclusions(&['/', '_'])`
     keeps `/` inside a word); there is no per-command dynamic provider or API to
     enumerate aliases as completion sources. `/lua` is documented in
     `scripting.md` but absent from `completions.txt`, illustrating that scripted
     commands are invisible to built-in completion unless a script registers an
     `on_complete` callback
     ([completions.txt](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/completions.txt#L1),
     [command.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/ui/command.rs#L66-L67),
     [command.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/ui/command.rs#L492-L501),
     [scripting.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/scripting.md#L12)).
     Provider ordering/priority and cancellation timeouts are absent; the only
     control surface is the boolean second return value (`lock`).

**Dead ends / follow-ups**
- Searched the `9463dc7` tree for manifest/dependency/permission/capability/
  signature/trust/sandbox terms, Lua 5.1/differential oracle harnesses, matcher
  benchmarks/prefilter crates, fixed-text alias APIs, REPL/profiling/telemetry
  APIs, and completion timeout/provider controls; no implementation was found beyond
  the pieces noted above. GitHub issue search for sandbox/manifest/alias
  expansion/completion timeout/timing profiler also found no existing feature
  proposal (only dependency-bump hits).
- [inference] highest-value hazards to verify with tests: `plugin.update` path
  traversal/hard-reset; stale `debug.sethook` after a raising trigger/alias
  callback; a looping `on_complete` callback freezing the Lua mutex; and whether
  adding a matcher prefilter changes observed ordering/side effects for triggers
  that share a line.

### 2026-12-21 — Queued scripting coverage

Inspected `dev` at commit [`9463dc7`](https://github.com/Blightmud/Blightmud/commit/9463dc735d6ce099701632c2a49a28f011be9398)
(2026-12-21; still the `dev` tip via `git ls-remote`). Load/reset mechanics,
store persistence, listener tables, and `script.on_reset` error behavior are
already covered in the two `2026-12-21` entries above; this entry addresses
B-066, B-067, B-068, B-082, B-093, and B-095 and references those entries.

1. **B-066 unload/reload deleted or moved scripts**
   - No per-script unload or loaded-script registry exists: loaded files are anonymous chunks in the shared VM (lifecycle §2). `script.load(path)` queues `Event::LoadScript(path)`, and `LuaScript::load_script` opens/reads the file only when the event runs; a missing/unreadable path returns `Err` and prints `Failed to load file: …` ([script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/script.rs#L15-L29), [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L459-L475), [lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L523-L534)).
   - `plugin.load(name)` checks `$DATA_DIR/plugins/<name>/main.lua` exists synchronously and then queues `LoadScript`; a deleted/moved plugin fails that check, with a check-then-open race if removed before the event runs ([functions.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/plugin/functions.rs#L129-L141), [handler.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/plugin/handler.rs#L29-L39)). Autoload (`on_state_created.lua`) calls `plugin.load` for each `plugin.enabled()` and prints failures ([on_state_created.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/on_state_created.lua#L1-L13)). `plugin.remove` deletes the directory and autoload entry but does not unload already-running code (lifecycle §3).
   - `script.reset()` is the only file-independent unload: it runs `on_reset` in the old state, builds a fresh default state (built-ins plus autoload plugins), and drops all old code/registrations regardless of whether source files still exist ([lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L554-L565), [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L263-L293)). `$CONFIG_DIR/*.lua` scripts are discovered only at startup when `-s/--script` is absent; reset does not re-read them, so they must self-reload with `script.reset(); script.load(path)` in an alias/`on_reset` ([lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L282-L308), [config_scripts.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/config_scripts.md#L13-L18)). Reload from a deleted/moved path still fails at `File::open`; moving needs whole reset plus explicit new path (plain `script.load(new)` on the old state duplicates registrations).
   - Gotcha: reset does not close the connection or reset GMCP negotiation; only Lua state and host timers reset, and the session store survives.

2. **B-067 GMCP support ownership**
   - `gmcp.register(mod)` only sends `Core.Supports.Add ["<mod> 1"]`; `gmcp.unregister(mod)` only sends `Core.Supports.Remove` ([gmcp.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/gmcp.lua#L88-L94)). There is no module-ownership table, refcount, script-generation tracking, or automatic `Core.Supports.Remove` on reset/unload/reload/quit. `gmcp.receivers` maps module to callbacks with no per-callback removal; `gmcp.receive` invokes immediately if `recv_cache[mod]` exists ([gmcp.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/gmcp.lua#L96-L104)).
   - `script.reset()` replaces the Lua state: `receivers` and `ready_listeners` disappear, but server-facing supports are untouched and previously registered modules are not replayed; the new `gmcp.lua` restores `gmcp_ready` and `recv_cache` from shared session-store keys `__gmcp_ready`/`__gmcp_recv_cache` ([gmcp.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/gmcp.lua#L4-L9), [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L274-L292)). Scripts calling `gmcp.register` inside `gmcp.on_ready` re-register after reload because `on_ready` fires immediately when restored ready is true; registering outside `on_ready` can duplicate `Supports.Add` or leave server updates with no receivers.
   - On `WONT GMCP` (`ProtoDisabled`), `_on_disable` only removes the tag and sets local `gmcp_ready=false`; it does not clear `recv_cache`, write `__gmcp_ready=false`, or notify listeners ([gmcp.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/gmcp.lua#L48-L53), [telnet.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/net/telnet.rs#L124-L138)). [inference] after WONT then `script.reset()` while connected, the new `gmcp.lua` reads stale `__gmcp_ready="true"` and treats GMCP as ready. On disconnect, the built-in `mud.on_disconnect` callback runs `_reset`, setting ready false and clearing the cache/store keys ([gmcp.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/gmcp.lua#L117-L122), [gmcp.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/gmcp.lua#L151-L153)).
   - Docs claim `gmcp.on_ready` stores one callback and a second overwrites the first, but the implementation appends all listeners and calls them immediately when ready; no `gmcp.is_ready` API exists ([gmcp.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/gmcp.md#L9-L15), [gmcp.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/gmcp.lua#L110-L115)). Manual cleanup is limited to calling `gmcp.unregister(mod)` yourself (e.g. in `on_reset` while still connected); no tracking lets scripts know what an old generation registered.

3. **B-068 on_unload / per-script teardown hook**
   - No `on_unload` API and no per-script registration ownership/removal. Cleanup hooks are global-per-VM, append-only tables: `script.on_reset(cb)` before whole reset, `blight.on_quit(cb)` on shutdown; neither has a remove registration ([script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/script.rs#L25-L29), [blight.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/blight.rs#L314-L318), [script.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/script.md#L36-L39), [blightmud.d.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/types/blightmud.d.lua#L448-L450)).
   - `on_reset` runs in the old state before `script.reset`; callbacks iterate via `pairs`, and one error aborts the remaining callbacks while reset still proceeds (lifecycle §3). `on_quit` runs only after the event loop breaks; `Event::Quit` calls `session.try_disconnect()` directly, so `mud.on_disconnect` is skipped and `IS_CONNECTED` is not set false (`mud.is_connected()` may still return true) ([lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L625-L659)). `on_quit` uses `pairs`; an error aborts the rest, and `output_stack_trace` sends `Event::Error` into the now-unread channel, so the trace is likely never displayed ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L400-L411), [util.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/util.rs#L4-L13)). Events queued from `on_quit` (`script.reset`, `script.load`, `mud.send`/`disconnect`) are never processed [inference from loop order].
   - Reload behavior: `on_reset` is the only pre-teardown point and is VM-wide, not per-script; it runs before the state is replaced and before host-side `TimerEvent::Clear(true)` ([lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L554-L565)). Old globals, listeners, triggers, aliases, timers, bindings, and `on_quit` listeners vanish with state; only session `store` survives. `fs.monitor` watches still leak across reset (lifecycle §3).

4. **B-082 inspect and clear Lua globals or stored variables**
   - The only user-facing eval/inspection surface is `/lua <code>`: it tries `load("return " .. code)`, falls back to `load(code)`, and pretty-prints non-empty results via `blight.output`; there is no globals/vars command, enumeration, named/bulk clear, confirmation, output cap, or secret redaction. `prettywrite` recursively prints tables (cycle marker) and quotes strings with `%q`, unbounded ([lua_command.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/lua_command.lua#L67-L168), [lua_command.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/lua_command.lua#L170-L198)). `_G`/`pairs`/`debug` code can be run manually because the state uses `Lua::unsafe_new()` with the full stdlib (deferred §1), but no ownership or safety layer exists.
   - Whole-VM clear `script.reset()` drops all globals/modules/listeners and recreates built-ins plus autoloaded plugins, retaining only session `store` userdata; there is no script-scoped global table because all scripts/plugins share `_G` ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L148-L207), [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L274-L292)). Clearing built-in globals via a `/lua` `_G` loop breaks built-ins; clearing `store` specifically makes a later `script.reset()` fail at `globals().get("store")?` [inference from code] ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L274-L276)).
   - Store API is only `session_write/session_read/disk_write/disk_read`: no list/keys/delete/clear, and writes take `(String, String)` so there is no nil delete (empty string remains a value). Session store survives reset; disk store persists at `store/data.ron` ([store.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/store.rs#L27-L60), [storage.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/storage.md#L1-L60), [blightmud.d.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/types/blightmud.d.lua#L766-L791)). Built-ins share session keys `__gmcp_ready`, `__gmcp_recv_cache`, `__echo_gmcp`, `__msdp_*` and disk key `__command_history`; values are plain strings with no secret store or redaction ([gmcp.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/gmcp.lua#L7-L9), [history.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/history.lua#L117-L125)). [inference] listing/clearing requires script-side iteration with no API guardrails.

5. **B-093 connection lifecycle and GMCP-unready hooks**
   - Exposed API: `mud.on_connect(host, port, info)`, `mud.on_disconnect()`, `mud.on_connect_failed()`, `mud.is_connected()`, `mud.connect/disconnect/reconnect` ([mud.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/mud.rs#L112-L131), [mud.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/mud.md#L50-L124)). Only `on_connect` receives arguments (`host`, `port`, `ConnectionInfo` host/port/tls/verify_cert/name/id); disconnect/failure get none, with no error/reason/host or transport-EOF marker. Callback tables are per-state, append-only, dropped on reset; errors abort remaining callbacks (lifecycle §5; tests assert numeric registration order, implementation uses `pairs`) ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L485-L528), [lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L1207-L1370)).
   - Ordering/gaps: `Event::Connect` calls `session.disconnect()` directly before spawning the connect thread, so `/connect`/`mud.connect` while already connected silently closes the old connection without firing `mud.on_disconnect` ([event.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/event.rs#L274-L278), [session.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/session.rs#L86-L100), [macros.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/macros.lua#L175-L207)). `Event::Connected` initializes the network thread, sets host, then calls `on_connect` with `IS_CONNECTED=true`; TLS/network-loop initialization failure after the TCP connect sends `Event::Disconnect`, so `on_connect` then `on_disconnect` run even though GMCP never negotiated ([event.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/event.rs#L279-L345), [tcp_stream.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/net/tcp_stream.rs#L65-L112)).
   - Transport EOF sends `Event::Info("Connection closed")` then `Event::Disconnect`; the handler runs only if `session.connected()`, disconnects, prints `Disconnecting from: host:port`, calls `on_disconnect`, then clears tags ([event_loop.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/net/event_loop.rs#L323-L327), [event.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/event.rs#L356-L378)). So EOF differs from local disconnect only by the preceding info/print lines; scripts receive no reason argument. `mud.is_connected()` reads a registry bool written only in connect/disconnect callbacks and not initialized in fresh states, so calling it before any lifecycle callback or after reset while connected likely errors [inference] ([lua_script.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/lua_script.rs#L485-L528), [mud.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/mud.rs#L128-L131)).
   - GMCP readiness: `ProtoEnabled(201)` from telnet `WILL`/`DO` triggers `_on_enable`, which adds the tag, sets ready and `__gmcp_ready=true`, sends `Core.Hello`, then calls ready listeners ([telnet.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/net/telnet.rs#L103-L123), [gmcp.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/gmcp.lua#L31-L46)). `WONT` → `ProtoDisabled` → `_on_disable` sets local ready=false only (no unready hook, cache/store untouched) ([telnet.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/net/telnet.rs#L124-L138), [gmcp.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/gmcp.lua#L48-L53)). No `gmcp.on_unready` and no `gmcp.is_ready`; closest are raw `core.on_protocol_disabled(201)`, `mud.on_disconnect`, or reading internal store key. On quit, `Event::Quit` breaks the loop after `try_disconnect()` without `on_disconnect`; only `blight.on_quit` fires ([lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L625-L657)).
   - Gotcha: `Event::Reconnect` guard is written `!host.is_empty() && !port > 0` (bitwise NOT on `u16`, not `port > 0`), so it accepts port 0 and rejects port 65535 [inference from expression] ([event.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/event.rs#L381-L393)). Connection-scoped state is never modeled: on reset/reload the connection stays open, `on_connect` is not re-fired, reloaded scripts must re-register `on_disconnect`, and GMCP readiness persists via store (B-067).

6. **B-095 timer behavior while disconnected**
   - Timers run on a dedicated host thread started at app startup; every 100 ms it emits `Event::TimerTick(start.elapsed().as_millis())`, and scheduled jobs emit `Event::TimedEvent(id)` from `jobs`/`core_jobs` ([timer.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/timer.rs#L98-L139), [lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L199-L201)). The main loop stays in `while let Ok(event) = main_thread_read.recv()` after disconnect; `TimedEvent`/`TimerTick` handlers invoke Lua with no connection check ([lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L340-L342), [lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L570-L599)).
   - Disconnect tears down transport/logging/parser state and fires callbacks, but sends no `TimerEvent::Clear` ([event.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/event.rs#L356-L378), [session.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/session.rs#L86-L100)). Only `timer.clear()` (user-only; `Clear(false)`), `script.reset()` (`Clear(true)`, user+core), and shutdown send clear/quit ([lua/timer.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/timer.rs#L73-L79), [lib.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lib.rs#L554-L565), [session.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/session.rs#L170-L175)). Thus `timer.add` and `timer.on_tick` keep firing after `/disconnect`, during connect attempts, and after failed connects; there is no pause/resume or reconnect reset. The `on_tick` millis value is elapsed time since timer-thread startup (process start), not a delta or per-connection clock ([timer.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/timer.rs#L108-L125), [timers.md](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/help/timers.md#L55-L59)). Built-in `tasks.lua` runs every tick through a core-mode `timer.on_tick` ([tasks.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/resources/lua/tasks.lua#L176-L199)).
   - Gotchas: a disconnected timer callback calling `mud.send` proceeds to `ServerSend`; with no `transmit_writer`, the event loop prints `No active session. Use '/connect <host> <port>'...` for each send, so periodic timers can spam notices while disconnected ([event.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/event.rs#L234-L241)). `timer.clear()` cannot stop core-mode timers/tasks; use `script.reset()` for a full clear. Test gap: `tests/timer_test.lua` arms a timer only inside `on_connect`, and timer unit tests call the tick/trigger methods manually; no disconnected-timer integration test ([timer_test.lua](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/tests/timer_test.lua#L1-L5), [lua/timer.rs](https://github.com/Blightmud/Blightmud/blob/9463dc735d6ce099701632c2a49a28f011be9398/src/lua/timer.rs#L265-L331)). BlightMud has no prepared-engine concept; the same Lua VM and timer thread persist across disconnect/reconnect.

**Dead ends / follow-ups**
- Searched the `9463dc7` tree and docs for `unload`, `reload`, `on_unload`, global/store listing/clearing, `gmcp.on_unready`, `gmcp.is_ready`, and timer disconnect/pause gating; nothing beyond the closest hooks above was found.
- [inference] hazards worth tests: stale `__gmcp_ready` after WONT GMCP + reset; `mud.is_connected()` before the first lifecycle callback or after reset; disconnected timer `ServerSend` notice spam; `on_quit` errors and queued events lost; silent disconnect when connecting while connected; `script.reset()` failing after `_G.store` is cleared.
