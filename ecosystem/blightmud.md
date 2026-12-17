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
