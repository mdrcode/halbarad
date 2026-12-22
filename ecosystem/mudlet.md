---
name: Mudlet
website: https://www.mudlet.org/
source: https://github.com/Mudlet/Mudlet
license: GPL-2.0-or-later
platforms: [Windows, macOS, Linux]
implementation: C++ (Qt)
scripting: Lua 5.1
interface: graphical
---

# Mudlet

## Research log

### 2026-12-17 — Initial scaffold

Seeded from the archived ecosystem survey in
[scripting-semantics-research.md](../plan/archive/scripting-semantics-research.md)
and
[scripting-ecosystem-compat.md](../plan/archive/scripting-ecosystem-compat.md).

- Cross-platform Qt desktop client with a per-profile Lua 5.1 interpreter.
- Packages (`.mpackage`) are ZIP archives containing XML definitions and
  resources; modules are synchronized back to their source.
- Automation surface is broad: triggers, aliases, timers, events, GMCP, UI
  widgets/miniconsoles, mapper, and persistence.
- Regex is available through `lrexlib` (PCRE, bound as `rex`) and Lua patterns.
- Triggers walk active root triggers in tree order; chains and filters gate
  child triggers. Alias expansion re-enters the alias path with depth limits.
- Output mutation keeps matching and display edits separate: triggers match the
  arrived line and span mapping keeps captures/later filters aligned.
  `deleteLine` is visual only; triggers still fire.
- GMCP is exposed as a parsed `gmcp` Lua table plus named events.
- Events include `sysDataSendRequest`, which can deny an outgoing send.
- Server-side package auto-install is possible via ATCP/GMCP.

**Source links:** [Trigger Engine](https://wiki.mudlet.org/w/Manual:Trigger_Engine),
[Alias Engine](https://wiki.mudlet.org/w/Manual:Alias_Engine),
[Lua Functions](https://wiki.mudlet.org/w/Manual:Lua_Functions),
[Event Engine](https://wiki.mudlet.org/w/Manual:Event_Engine),
[Package Manager](https://wiki.mudlet.org/w/Manual:Package_Manager),
[TriggerUnit.cpp](https://github.com/Mudlet/Mudlet/blob/development/src/TriggerUnit.cpp),
[AliasUnit.cpp](https://github.com/Mudlet/Mudlet/blob/development/src/AliasUnit.cpp).

### 2026-12-17 — Completion

Scope: command-line completion (`TCommandLine` / `TCommandLineCompletion`, shared by the GUI and the headless session). The script editor's Lua autocomplete is a separate edbee feature and is not covered here. Source links below are pinned to development @ `cd8c1a6` (2026-12-17).

**1. Word completion vs. line completion**

- **Word completion: yes.** `Tab` and `Shift+Tab` complete the *final word* of the command line, cycling through matching words and stopping at either end; `Escape` ends the cycle. Candidates are matching words from the main console's last **500** lines plus per-command-line script suggestions, excluding the blacklist. See [`TCommandLineCompletion.cpp`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/TCommandLineCompletion.cpp#L30-L112) and [`TCommandLine.cpp`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/TCommandLine.cpp#L1516-L1527). The wiki's [Technical Manual](https://wiki.mudlet.org/w/Manual:Technical_Manual/en#Command_Line_Auto-Completion.2C_Tab-Completion_and_Command_History) says "last 100 lines"; current source uses 500, so the wiki count is stale. [PR #11596](https://github.com/Mudlet/Mudlet/pull/11596) also describes 500 lines.
- **Only the line-final word, not the word under the cursor.** `tabComplete()` matches `(\w+)$` against the whole `toPlainText()` and `handleTabCompletion()` puts the cursor at the end. The [2017 forum issue #676](https://github.com/Mudlet/Mudlet/issues/676) records the same limitation ("Tab completion does not seem to work in the middle of command, only at the end").
- **Line completion: not through Tab, and there is no API to register whole-line candidates.** The only line-level completion is command-history "autocompletion" on `Up`/`Down` when text has been typed and "Highlight history" is on (default `true`): it replaces the line with a history entry whose `startsWith(typed)` matches, walking older/newer and returning to what was typed. With an empty line, `Up`/`Down` just browse history. See [`TCommandLineCompletion.cpp`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/TCommandLineCompletion.cpp#L129-L158), [`Host.h`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/Host.h#L1173), and [`TCommandLine.cpp`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/TCommandLine.cpp#L1578-L1615). The Technical Manual calls this "Autocompletion" as distinct from "Tab completion". The headless C++ API mirrors it as `THeadlessSession::completeCommandLineFromHistory()` ([`docs/headless.md`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/docs/headless.md#L2202-L2245), [PR #12590](https://github.com/Mudlet/Mudlet/pull/12590)); it is not a Lua API.

**2. Matching and replacement semantics**

- **Strict prefix → whole-last-word replacement, not fuzzy.** Buffer candidates come from `(?<!\w)<typed>\w+`; suggestions from `^<typed>\w+`; both use `CaseInsensitiveOption | UseUnicodePropertiesOption`. The result is `userWords + proposal`, i.e. the text before the last word plus the chosen candidate, replacing the whole last word (not merely appending a suffix). [`TCommandLineCompletion.cpp`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/TCommandLineCompletion.cpp#L60-L112). There is no fuzzy, substring, camel-case, typo, or user-supplied regex/pattern matching.
- **Only a line-final word can match.** After a space or punctuation, `Tab` does nothing; [PR #12494](https://github.com/Mudlet/Mudlet/pull/12494) fixed an older bug that injected a random buffer word in that case.
- History line completion also uses a strict prefix, but case-sensitively (`history[i].startsWith(result.typed)`) rather than case-insensitively ([`TCommandLineCompletion.cpp`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/TCommandLineCompletion.cpp#L147-L152)).
- Suggestions with punctuation do not complete: the docs restrict a suggestion to a single word of `0-9A-Za-z_` ([`Manual:Mudlet_Object_Functions#addCmdLineSuggestion`](https://wiki.mudlet.org/w/Manual:Mudlet_Object_Functions#addCmdLineSuggestion)); a [2021 forum report](https://forums.mudlet.org/viewtopic.php?p=46425#p46425) found `xx.yyyyyy` failed and had to add only the `yyyyyy` part. [PR #4444](https://github.com/Mudlet/Mudlet/pull/4444) notes that `/help` completes only by registering `help`, because `/` is outside the word matched by the regex.

**3. Built-in / slash / Lua commands for adding words or lines**

- **No built-in slash-command completion registry found.** Slash-prefixed names are ordinary aliases; register the word after `/` (see #4444 above). The only automatic source is the main console's recent output; no command is needed for that.
- **Lua word-suggestion API:** `addCmdLineSuggestion([name], suggestion)`, `removeCmdLineSuggestion([name], suggestion)`, `clearCmdLineSuggestions([name])`. Documented as available in Mudlet **4.11+** ([wiki](https://wiki.mudlet.org/w/Manual:Mudlet_Object_Functions#addCmdLineSuggestion), [4.11 release notes](https://www.mudlet.org/2021/03/4-11-smoother-mapper/), [PR #4444](https://github.com/Mudlet/Mudlet/pull/4444)); implementation in [`TLuaInterpreterMudletObjects.cpp`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/TLuaInterpreterMudletObjects.cpp#L186-L205).
- **Lua blacklist API:** `addCmdLineBlacklist([name], word)`, `removeCmdLineBlacklist([name], word)`, `clearCmdLineBlacklist([name])`. Added in **4.17.0** ([PR #6509](https://github.com/Mudlet/Mudlet/pull/6509)); implementation in [`TLuaInterpreterUI.cpp`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/TLuaInterpreterUI.cpp#L368-L387). I did not find these functions on the fetched `Manual:Lua_Functions` wiki page; source, PR, `lua-function-list.json`, and tests are the evidence.
- Optional `name` selects the command line; omitted or empty means `main`, and `createCommandLine()` or a mini console's `enableCommandLine()` creates named lines that can be targeted (`TMainConsole::commandLineNamed`, [`TMainConsole.cpp`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/TMainConsole.cpp#L2851-L2907); [PR #4444](https://github.com/Mudlet/Mudlet/pull/4444)).
- **No API accepts whole lines or patterns.** The APIs take one word/suggestion string only. There is an argument-handling trap: `addCmdLineSuggestion("word")` treats the lone argument as a word for the main line, while `clearCmdLineSuggestions("word")` treats it as a command-line name; the tests pin this asymmetry ([`CommandLine_spec.lua`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/mudlet-lua/tests/CommandLine_spec.lua#L91-L140)). [Issue #9794](https://github.com/Mudlet/Mudlet/issues/9794) fixed an earlier bug where a trailing argument made `clearCmdLineSuggestions` clear the main line.

**4. Runtime addition by user scripts**

- **Words: yes.** Scripts can call the suggestion/blacklist functions at runtime (from aliases, triggers, timers, events, etc.), and remove or clear them again. Each `TCommandLine` holds a `QSet<QString>` for suggestions and one for the blacklist ([`TCommandLine.h`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/TCommandLine.h#L157-L165)); they persist for the profile's run until removed/cleared. [Issue #4981](https://github.com/Mudlet/Mudlet/issues/4981) clarified that script-added suggestions are a separate set and do not expire with buffer suggestions; the reported confusion was the word-only punctuation limitation.
- **Lines or patterns at runtime: unsupported.** There is no Lua function or internal hook that adds a full-line candidate or a matching pattern; completion matching is fixed in `TCommandLineCompletion::tabComplete()`.

**5. Custom "sub" completer / provider callback**

- **Unsupported: only static word lists plus the built-in buffer scan.** `handleTabCompletion()` passes the line, buffer, `commandLineSuggestions`, and `tabCompleteBlacklist` to a hard-coded C++ method; there is no Lua callback or provider interface ([`TCommandLine.cpp`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/TCommandLine.cpp#L1516-L1527), [`TCommandLineCompletion.h`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/src/TCommandLineCompletion.h#L30-L47)). `TCommandLineCompletion` is an internal C++ class shared with the headless front-end, not a scripting extension point; the headless API exposes the same algorithm (`completeCommandLine()`) rather than a custom provider ([PR #12589](https://github.com/Mudlet/Mudlet/pull/12589), [`docs/headless.md`](https://github.com/Mudlet/Mudlet/blob/cd8c1a6081dd9382c1950c3edf99dbd229808f55/docs/headless.md#L2202-L2245)).
- Long-standing custom-hook requests: [issue #676](https://github.com/Mudlet/Mudlet/issues/676) (2013 Launchpad / 2017 GitHub) asked for a hook to do async/context-aware completion (e.g. MUD-derived or database-backed candidates); it was closed in 2018 with "There has not been much interest in such a feature." A [2011 forum thread](https://forums.mudlet.org/viewtopic.php?t=2447) asked for dynamic tab completion and a maintainer confirmed readline-style completion was not possible.
- **Inference:** scripts can approximate contextual completion by calling `clearCmdLineSuggestions()` and `addCmdLineSuggestion()` on events/aliases, but they cannot supply candidates synchronously when Tab is pressed, change matching semantics, or register patterns.

**6. User feedback (bugs, requests, pain points)**

- **Custom completion gap:** [forum 2011](https://forums.mudlet.org/viewtopic.php?t=2447) and [issue #676](https://github.com/Mudlet/Mudlet/issues/676) are explicit requests for a completion hook/contextual provider; #676 was closed as low interest, so the gap remains. The [2017 thread](https://github.com/Mudlet/Mudlet/issues/676) also complained completion only worked at the end of a command.
- **Predefined word lists:** [issue #3202](https://github.com/Mudlet/Mudlet/issues/3202) ("Tab Completion similar to zMUD") and [issue #4107](https://github.com/Mudlet/Mudlet/issues/4107) requested script-defined completion lists for hard-to-spell lore names/commands; [PR #4444](https://github.com/Mudlet/Mudlet/pull/4444) implemented `addCmdLineSuggestion` in 4.11. A [2021 forum post](https://forums.mudlet.org/viewtopic.php?p=46425#p46425) reported suggestions appeared to expire; after investigation, the real issue was punctuation in `xx.yyyyyy`, leading to documentation clarifying the word-only restriction ([issue #4981](https://github.com/Mudlet/Mudlet/issues/4981)).
- **Filtering request:** [PR #6509](https://github.com/Mudlet/Mudlet/pull/6509) added the blacklist in 4.17 specifically to hide allied names with spellings similar to enemy names during fights.
- **API sharp edges:** [issue #9794](https://github.com/Mudlet/Mudlet/issues/9794) (extra argument silently cleared main-line suggestions) and [issue #9651](https://github.com/Mudlet/Mudlet/issues/9651) (seven command-line functions read a stale Lua stack slot with no arguments) show confusion/bugs around the argument conventions.
- **Performance:** [PR #11596](https://github.com/Mudlet/Mudlet/pull/11596) says each Tab used to split the last 500 lines (~30k pieces), measure worst-case 135 ms with a 500-word blacklist, and reduced that to 4.2 ms; motivation: "Tab is pressed by a person and should feel instant."
- **Security/password bug:** [issue #10971](https://github.com/Mudlet/Mudlet/issues/10971) reported that Tab/Shift+Tab still performed completion at a hidden-input password prompt and could rewrite the masked password with a word from game output. It was fixed by [PR #11126](https://github.com/Mudlet/Mudlet/pull/11126) moving passwords into a dedicated box where Tab stays in that box ([#10972](https://github.com/Mudlet/Mudlet/pull/10972) was closed in favor of #11126).
- **Accidental insertion:** [PR #12494](https://github.com/Mudlet/Mudlet/pull/12494) fixed Tab after punctuation appending the latest buffer word (`look .` became `look .overhead`); motivation: "Tab completion should never put text the player didn't ask for into a command they're about to send."
- **History/line-completion regressions:** [issue #5930](https://github.com/Mudlet/Mudlet/issues/5930) reported Up/Down deleting highlighted text; fixed by [PR #12404](https://github.com/Mudlet/Mudlet/pull/12404). [PR #12751](https://github.com/Mudlet/Mudlet/pull/12751) fixed Down after an Up-history completion clearing the typed line; [PR #12754](https://github.com/Mudlet/Mudlet/pull/12754) fixed a wrapped Tab completion staying hidden; [PR #12766](https://github.com/Mudlet/Mudlet/pull/12766) fixed input-line growth and history behavior for CJK IME text.
- **Headless/embedder gaps:** [PR #12588](https://github.com/Mudlet/Mudlet/pull/12588), [PR #12589](https://github.com/Mudlet/Mudlet/pull/12589), and [PR #12590](https://github.com/Mudlet/Mudlet/pull/12590) added suggestion/blacklist readback and word/history completion to headless Mudlet after packages' completion suggestions were being discarded in embedded apps.
- No substantive praise found in the sampled issues/forum threads; feedback is predominantly requests for custom/predefined completion and bug reports around accidental input, passwords, history navigation, and performance. (This is a sample of search hits, not a quantitative survey.)

### 2026-12-21 — Scripting lifecycle

Scope: loading scripts/packages/modules, unload/reload/delete APIs, temporary vs.
permanent items, event handlers, error behavior, and state that outlives unload.
Source links are pinned to `development` @ [`ebc7391`](https://github.com/Mudlet/Mudlet/commit/ebc739162dcea255fb69b6409daf1df4b896750c) (2026-12-21).

**1. One Lua state, and the script APIs that exist**

- **One shared Lua 5.1 state per profile, not per package/script.** Each `Host`
  (profile) owns one `TLuaInterpreter` ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L272-L275));
  it opens one `lua_State` with `luaL_newstate()` and closes it on destruction
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L723-L746),
  [`#L7504-L7507`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L7504-L7507)).
  All of a profile's scripts, events, triggers, aliases, timers, and modules
  execute against that state's `_G`; there is no package sandbox. [inference] Any two
  packages can collide over globals, `package.loaded`, and `_G` names.
- **No `loadScript()`, `addScript()`, `deleteScript()`, or Lua
  `unregisterEventHandler()`.** The pinned tree's function list has
  `appendScript`, `getScript`, `permScript`, `setScript` and
  `killAnonymousEventHandler`
  ([`lua-function-list.json`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/lua-function-list.json#L24),
  [`#L298`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/lua-function-list.json#L298),
  [`#L399`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/lua-function-list.json#L399),
  [`#L598`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/lua-function-list.json#L598)),
  and the test suite states "Permanent scripts cannot be removed from Lua, only
  blanked and disabled"
  ([`Other_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Other_spec.lua#L4442-L4446)).
  `Host::unregisterEventHandler()` is a C++ internal used only to detach a
  script item's declarative event list
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L3840-L3845)).
- **Script editor items are permanent items with a small CRUD API.**
  `permScript(name, parent, code)` ([wiki](https://wiki.mudlet.org/w/Manual:Lua_Functions#permScript),
  [`TLuaInterpreterMudletObjects.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterMudletObjects.cpp#L1452-L1480)),
  `getScript(name[, occurrence])` ([wiki](https://wiki.mudlet.org/w/Manual:Lua_Functions#getScript),
  [`#L997-L1024`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterMudletObjects.cpp#L997-L1024)),
  `setScript(name, code[, occurrence])` ([wiki](https://wiki.mudlet.org/w/Manual:Lua_Functions#setScript),
  [`#L2068-L2110`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterMudletObjects.cpp#L2068-L2110)),
  and Lua-side `appendScript()` which is just `getScript()` + `setScript()`
  ([`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L213-L231)).
  `enableScript(name)` / `disableScript(name)` toggle **every** script with that
  name ([`TLuaInterpreterMudletObjects.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterMudletObjects.cpp#L397-L409),
  [`#L451-L463`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterMudletObjects.cpp#L451-L463);
  [`ScriptUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ScriptUnit.cpp#L299-L374)).
  Duplicate names are indexed by 1-based occurrence against creation order;
  there is no rename/delete binding.
- **`permScript()` creates the item disabled, but its body runs immediately.**
  `createPermScript()` registers the `TScript`, calls `setScript(luaCode)` (which
  compiles and executes the chunk when compilation is unblocked), deletes the
  item and raises a Lua error if parsing or the body fails, then marks it
  inactive
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L8975-L9005);
  [`TScript.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TScript.cpp#L136-L146)).
  Tests pin both "body runs immediately" and the failed-creation rollback
  ([`Other_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Other_spec.lua#L4496-L4549),
  [`#L4790-L4795`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Other_spec.lua#L4790-L4795)).
- **`setScript()` / `appendScript()` run the new body immediately too**, even on
  an item that was created inactive, and raise the Lua error on failure
  ([`Other_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Other_spec.lua#L4640-L4668)).
  On a runtime failure `setScriptCode()` restores the old source by calling
  `setScript(oldCode)` again
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L9027-L9032));
  [inference] that rollback recompiles and reruns the old body, so its side
  effects happen again. Enabling a previously created `permScript()` does not
  rerun its body (it was already compiled), while a script skipped as inactive
  during profile load stays pending and runs once when first enabled
  ([`ScriptUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ScriptUnit.cpp#L320-L360),
  [`#L376-L401`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ScriptUnit.cpp#L376-L401)).
- **Profile load vs. package import.** During profile loading script compilation
  is blocked until `Host::startProfileScripts()` clears `mBlockScriptCompile`,
  loads Mudlet's Lua global library, orders modules by priority (negative-priority
  modules before the profile's script items, the rest after), compiles script
  items, and reports scripts that failed to run
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L891-L944)).
  `XMLimport::readScript()` sets active state, registers the item, calls
  `setScript()` as the `<script>` element is read, records compile/runtime
  errors per item, and registers `<eventHandlerList>` entries
  ([`XMLimport.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/XMLimport.cpp#L1908-L1951)).
  During a normal package install after profile start compilation is not blocked,
  so script bodies run as their XML is read; [inference] a package script marked
  `isActive="no"` still runs its top-level body during install because
  `TScript::setScript()` does not consult active state
  ([`TScript.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TScript.cpp#L136-L145),
  [`XMLimport.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/XMLimport.cpp#L1912-L1938)).

**2. Packages, modules, install, uninstall, reload**

- **Package/module loading is file/XML based, not `require`-style script
  loading.** Packages install from `.mpackage`/zip/XML; modules are packages
  installed from a file and optionally synced back. Lua exposes `installPackage`,
  `uninstallPackage`, `installModule`, `uninstallModule`, `reloadModule`
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L3533-L3606)).
  `installPackage`/`installModule` wait out an in-progress profile save before
  installing ([`#L3518-L3545`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L3518-L3545)).
- **Install flow.** `Host::installPackage()` unpacks the archive, reads each XML
  file with `XMLimport`, and the XML importer creates per-kind master folders
  named after the package with `mPackageName` set (packages/modules use these as
  ownership roots)
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L4938-L4972),
  [`XMLimport.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/XMLimport.cpp#L76-L152)).
  Item-level Lua/pattern failures do not abort the install: the broken item is
  kept, `installPackage()` still returns success with a warning string, and the
  error is appended to the deferred install event
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5095-L5140),
  [`#L5176-L5215`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5176-L5215)).
  `sysInstall` and the detailed event (`sysInstallPackage`, `sysInstallModule`,
  `sysSyncInstallModule`, `sysLuaInstallModule`) are raised from a `0ms`
  single-shot after the install returns
  ([`#L5146-L5216`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5146-L5216));
  if the package was uninstalled before that fires, the events are suppressed
  ([`#L5164-L5171`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5164-L5171)).
- **Install/uninstall during install is deferred, not re-entrant.** A package
  script that calls `uninstallPackage()` on its own still-installing package has
  the request queued (`mUninstallsDeferredByAnInstall`) and carried out after the
  import/install events finish; this is the supported package auto-updater
  pattern
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5485-L5502),
  [`ScriptUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ScriptUnit.cpp#L83-L135)).
  A test pins install event ordering (`sysInstall`/`sysInstallPackage` before
  `sysUninstall`/`sysUninstallPackage`) and that everything is removed afterward
  ([`Package_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Package_spec.lua#L2225-L2274)).
- **Uninstall flow and automatic cleanup.** `uninstallPackage()` first raises
  `sysUninstall` and the detailed event (`sysUninstallPackage`,
  `sysUninstallModule`, `sysSyncUninstallModule`, `sysLuaUninstallModule`) while
  package metadata is still readable; handlers use this to tear down their own
  state (the bundled `generic_mapper` kills all registered anonymous handlers on
  `sysUninstallPackage`:
  [`generic_mapper.xml`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/packages/generic_mapper/generic_mapper.xml#L4870-L4897)).
  It then removes each unit's package-owned item tree, drops package metadata,
  removes the package folder, unloads package fonts, and schedules a profile save
  on the next event loop turn
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5527-L5552),
  [`#L5572-L5601`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5572-L5601),
  [`#L5640-L5654`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5640-L5654)).
  Tests cover package metadata still being available during the event, item/folder
  removal, and removal of the compiled item functions (`Trigger<ID>`,
  `Alias<ID>`, `Key<ID>`, `Action<ID>`)
  ([`Package_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Package_spec.lua#L1068-L1113),
  [`#L1115-L1174`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Package_spec.lua#L1115-L1174)).
- **What `uninstallPackage()` does *not* clean up.** It removes Lua items owned
  via `mPackageName` (the package master folders and descendants), not arbitrary
  Lua state. Globals defined by package script bodies, closures/upvalues, and
  anonymous event handlers survive uninstall unless the package's own
  `sysUninstall*` handler kills/deletes them; temporary items created by package
  scripts also survive (they have no package name). [inference] Permanent
  items created at runtime by `permScript()`/`permTimer()`/etc. from a package
  script are likewise profile-owned (the `create*` functions do not inherit
  `mRunningScript.package`), so they are not collected by
  `uninstallPackage()`; only items nested under a package master folder are.
  Add-on commands are the exception: `addCommand()` records the calling package
  from the Lua stack and `signal_packageRemoved` removes that package's commands
  ([`TLuaInterpreterUI.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterUI.cpp#L5616-L5631),
  [`#L5748-L5761`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterUI.cpp#L5748-L5761);
  [`mudlet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet.cpp#L1233-L1244),
  [`#L3911-L3916`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet.cpp#L3911-L3916)).
  [inference] Labels/miniconsoles/other widgets made by package scripts have no
  teardown connected to `signal_packageRemoved`; they persist until explicitly
  deleted, reset, or the profile closes.
- **Module reload reuses the same Lua state.** `reloadModule()` performs a
  `ModuleSync` uninstall followed by a `ModuleSync` install from the same file
  inside the running state
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L1665-L1729));
  it rebuilds module-owned items and metadata but does not reset Lua. Thus
  globals, closures, temp items, and anonymous handlers from the old module run
  remain. [inference] Registering a new closure with
  `registerAnonymousEventHandler()` on every reload accumulates handlers,
  whereas registering a function *name* string deduplicates by function source
  ([`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1072-L1123)).
  Reload is deferred if a profile save is running
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L1679-L1700)).

**3. Events and callbacks**

- **Two event paths: declarative script-item handlers and anonymous Lua
  handlers.**
  - Script items carry `eventHandlerList`; `TScript::setEventHandlerList()`
    registers/unregisters them with `Host::mEventHandlerMap`, and
    `TScript::~TScript()` detaches them on deletion/uninstall
    ([`TScript.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TScript.cpp#L52-L86)).
    They only fire while the script and all ancestors are active
    ([`TScript.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TScript.cpp#L116-L122)).
    Package/editor deletion therefore automatically removes this kind of handler.
  - Lua `registerAnonymousEventHandler(event, func_or_name[, isOneShot])` is a
    Lua wrapper in `Other.lua` backed by local `handlers` and
    `handlerIdsToHandlers` tables; the C++ binding is overwritten after startup
    ([`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1060-L1070),
    [`#L1089-L1201`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1089-L1201);
    [`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L3812-L3824)).
    Removal is `killAnonymousEventHandler(id)`, which returns `true` or
    `nil, "Handler with ID ... not found."`
    ([`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1203-L1221)).
    These handlers are **not** tied to a script item or package and are not
    removed by `delete_script`/`uninstallPackage`.
- **Dispatch semantics.** Events run C++ script-item handlers first, then
  anonymous Lua handlers; `*` wildcard handlers are matched in both paths
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L3906-L3970)).
  The Lua dispatcher runs event-specific handlers then `*` handlers from a
  copied list; dispatch order is explicitly "not preserved", a handler
  registered mid-dispatch waits for the next event, and one killed/replaced
  mid-dispatch is skipped
  ([`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1235-L1272)).
  One-shot handlers remove themselves after running; if they error they are
  removed, while returning `true` keeps them for another event
  ([`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1127-L1190);
  [`Other_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Other_spec.lua#L5272-L5345)).
  A one-shot that keeps re-raising its own event is removed with an error after
  the configured generation/burst limits
  ([`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1065-L1067),
  [`#L1157-L1162`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1157-L1162)).
- **Handler errors are contained and logged.** Lua anonymous handlers are
  called through `pcall`; an error is reported via `showHandlerError()`, and
  remaining handlers still run
  ([`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1260-L1269);
  [`Other_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Other_spec.lua#L5230-L5255)).
  Script-item/trigger/alias/timer/button callbacks use `lua_pcall` and log to the
  error console, echoing to the main console only when `mEchoLuaErrors` is
  enabled
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L6422-L6457),
  [`#L6499-L6535`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L6499-L6535);
  [`Miscallaneous_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Miscallaneous_spec.lua#L4399-L4410)).
  Parse/runtime errors in `setScript()`/`permScript()` are different: they raise
  back to the Lua caller and, for `permScript`, abort item creation
  ([`Other_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Other_spec.lua#L4490-L4537)).

**4. Temporary vs. permanent items, and deletion**

- **`tempTimer`, `tempTrigger`/`tempRegexTrigger`/..., `tempAlias`, `tempKey`**
  create top-level temporary items marked `isTemporary()`
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L9076-L9105),
  [`#L9124-L9150`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L9124-L9150),
  [`#L9173-L9192`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L9173-L9192),
  [`#L9230-L9247`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L9230-L9247)).
  A Lua-function callback is held as a registry reference (`luaL_ref` /
  `mLuaFunctionRef`) and unref'd by the item's destructor; items with
  string/compiled scripts use the shared Lua state
  ([`TLuaInterpreterMudletObjects.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterMudletObjects.cpp#L3103-L3139)).
  A non-repeating temp timer removes itself after firing; an expiring temp
  trigger decrements its count and removes itself at zero (returning `true` from
  the callback extends it)
  ([`TTimer.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTimer.cpp#L254-L271),
  [`TTrigger.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.cpp#L2242-L2253),
  [`#L2623-L2634`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.cpp#L2623-L2634)).
  Deletion is deferred to safe points: end of a line pass (`Host::incomingStreamProcessor`),
  a 1-minute offline purge timer (`slot_purgeTemps`), and reset/flush points
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L3742-L3770),
  [`#L3782-L3790`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L3782-L3790),
  [`#L405-L442`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L405-L442)).
- **Temporary items are not persisted** in profile saves: export skips temporary
  aliases, timers, triggers, and keys
  ([`XMLexport.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/XMLexport.cpp#L940-L977)).
- **`killTimer`/`killTrigger`/`killAlias`/`killKey` only kill top-level
  temporary items; permanent items cannot be removed from Lua.** Attempts return
  `false` for a permanent item
  ([`TriggerUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TriggerUnit.cpp#L1273-L1316),
  [`TimerUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TimerUnit.cpp#L516-L548),
  [`AliasUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/AliasUnit.cpp#L519-L548),
  [`KeyUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/KeyUnit.cpp#L300-L330);
  [`Other_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Other_spec.lua#L3972-L3979)).
  Permanent triggers/aliases/timers/keys/buttons/scripts are edited or deleted in
  the GUI, removed by package uninstall, or replaced by reloading the profile;
  script items can be blanked and disabled, but not deleted, from Lua.
- **Item deletion clears per-item compiled globals, not arbitrary state.**
  Destructors for trigger/alias/timer/key/action/script items unregister the
  item and unref its Lua function; trigger/alias/timer/key/action destructors
  also delete the generated global `Trigger<ID>`/`Alias<ID>`/`Timer<ID>`/
  `Key<ID>`/`Action<ID>` function
  ([`TTrigger.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.cpp#L658-L676),
  [`TTimer.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTimer.cpp#L69-L83),
  [`TAlias.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TAlias.cpp#L66-L78),
  [`TKey.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TKey.cpp#L54-L64),
  [`TAction.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TAction.cpp#L54-L73)).
  `TScript` itself has no generated global and its destructor only detaches
  event-list registrations and unregisters the item
  ([`TScript.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TScript.cpp#L52-L62));
  globals assigned by a script body are untouched. The editor's Delete action
  unregisters and deletes the `TScript`
  ([`EditorDeleteItemCommand.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/EditorDeleteItemCommand.cpp#L398-L407)):
  its declarative event list goes away, but anonymous handlers, temp items, and
  globals it created remain.
- **Actions/buttons are a naming trap.** `tempButton()` and
  `tempButtonToolbar()` create `TAction` items without marking them temporary
  and without any `killButton`/`deleteButton` Lua API; the source notes a toolbar
  is saved with the profile "where Lua cannot remove it"
  ([`TLuaInterpreterMudletObjects.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterMudletObjects.cpp#L2478-L2538),
  [`#L2556-L2557`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterMudletObjects.cpp#L2556-L2557)).
  Package-owned actions are removed on `uninstallPackage()`.

**5. `resetProfile()` and the clean-slate path**

- **`resetProfile()` is asynchronous and closes the Lua state.** Phase 1 refuses
  if a reset is already running or a nested event loop is being pumped, stops
  all trigger/alias/timer/key processing, and queues phase 2 with `0ms`
  single-shot ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L1784-L1809)).
  Phase 2 emits `signal_profileResetting`, removes all temporary aliases/timers/
  triggers/keys, non-persistent stopwatches and media, clears Lua map-info
  contributors, `mEventHandlerMap`, `mAnonymousEventHandlerFunctions`,
  `mEventMap`, adaptive-layout owners and mapper-button mode, aborts downloads,
  snapshots saved variables, calls `initLuaGlobals()` (which `lua_close()`s the
  old state and opens a fresh one), restores the snapshot, reloads Mudlet's Lua
  library, unblocks compilation, recompiles all permanent item units and script
  items, reports load failures, and raises `sysLoadEvent` with a `false`/reset
  indicator
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L1872-L1978),
  [`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L7613-L7636)).
- **Consequences:** all old closures/upvalues, anonymous event handlers, temp
  timers/triggers/aliases/keys, registry function references, and unsaved globals
  die with the old state; active script items rerun their top-level bodies and
  script-item event handlers are re-registered (inactive script items skip the
  body but get their declarative handlers re-attached)
  ([`ScriptUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ScriptUnit.cpp#L376-L400),
  [`TScript.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TScript.cpp#L184-L190)).
  Variables marked saved for the profile are restored (tests pin the values and
  that an unsaved global comes back `nil`:
  [`Miscallaneous_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Miscallaneous_spec.lua#L4032-L4071)),
  and `resetProfile()` itself does not uninstall packages or delete their files.
  Add-on commands are removed on `signal_profileResetting` regardless of owner
  ([`mudlet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet.cpp#L3911-L3913)).
  A test also verifies a temp timer created by a `lua_close` finalizer cannot
  fire after the state is replaced
  ([`Miscallaneous_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Miscallaneous_spec.lua#L3987-L4000)).

**6. Practical gotchas**

- **Do not look for `loadScript`/`deleteScript`/`unregisterEventHandler`** in
  Mudlet Lua: they do not exist. Use `permScript`/`setScript`/`appendScript` for
  permanent scripts, `kill*` only for temporary triggers/aliases/timers/keys,
  and `killAnonymousEventHandler(id)` for Lua event handlers. Removing a script
  item means blanking+disabling it from Lua or deleting/uninstalling it from the
  editor/package layer.
- **Setting/creating a script runs its body even if the item ends up disabled**,
  and a failed `setScript` restores the previous code by re-running it
  ([inference] for side effects). Treat script-item code as top-level setup that
  executes at create/save/load/reset time, not only when enabled.
- **Package uninstall is not a Lua-state reset.** `sysUninstall` /
  `sysUninstallPackage` fire before item teardown specifically so packages can
  kill anonymous handlers and remove temp items/globals themselves (see
  `generic_mapper`). If they do not, those callbacks/globals/timers can outlive
  the package and, for handlers, still fire on the shared state.
- **Module reload is an in-place uninstall/reinstall**; it does not reset Lua.
  Expect old globals/closures/temp items to persist and closure-based anonymous
  handlers to accumulate unless cleaned up in an uninstall/sync handler.
- **Profile reset is the only automatic full purge** of unsaved Lua state and
  anonymous handlers; it is async, refuses during nested event pumping, and
  preserves only saved profile variables. Event/package install ordering is
  deferred (`sysInstall*` on a 0ms timer, uninstall events before removal), so
  handlers must not assume items are already gone during `sysUninstall*` or
  already fully wired during the script body that runs during import.

### 2026-12-21 — Deferred scripting follow-ups

Scope: the six deferred scripting issues in `plan/backlog.md` /
`plan/archive/scripting-design-v1.md`: B-058 package management/capabilities, B-059
portability/PUC Lua, B-060 matcher prefilters, B-062 alias fast path, B-064
observability, and B-096 scripted completion (gap-fill only). Source links are
pinned to `development` @
[`ebc7391`](https://github.com/Mudlet/Mudlet/commit/ebc739162dcea255fb69b6409daf1df4b896750c)
(2026-12-21), the same commit as the lifecycle entry. Package install/uninstall/
reload flow and completion basics are covered in the 2026-12-17 Completion and
2026-12-21 Scripting lifecycle entries and are referenced, not repeated, below.

**B-058 — Packages: manifest, distribution, update, capabilities, trust**

- **Format and import.** A package/module is a `.mpackage`/`.zip` archive with a
  root XML file, or a loose `.xml`/`.trigger` file passed to `installPackage()`
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L4386),
  [`#L4758-L4767`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L4758-L4767)).
  The archive may carry a `config.lua` manifest: it is run in a throwaway Lua
  state with only `base`/`table`/`string`/`math` and `io`, `os`, `debug`,
  `require`, `load*`, `getfenv`/`setfenv`, `raw*`, `package` stripped
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5732-L5778)),
  under a 10,000,000-instruction hook so a manifest cannot hang the UI/headless
  thread
  ([`#L5806-L5827`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5806-L5827)).
  All global string/boolean assignments become package metadata (`mpackage`,
  `author`, `version`, `title`, `description`, `icon`, `helpURL`, `dependencies`,
  `mobile`)
  ([`#L5829-L5871`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5829-L5871);
  exporter writes the same fields:
  [`dlgPackageExporter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/dlgPackageExporter.cpp#L2479-L2498)).
  A bad/absent manifest falls back to the archive filename and loses details
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L4778-L4819)).
- **Distribution and updates.** The Package Manager downloads a single hardcoded
  index from Mudlet's GitHub repository (`mudlet-package-repository`, `main`
  branch) into the profile as `mpkg.packages.json`
  ([`dlgPackageManager.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/dlgPackageManager.cpp#L391-L397)),
  keyed by `mpackage`
  ([`#L562-L566`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/dlgPackageManager.cpp#L562-L566)).
  Installing/updating fetches the index's `filename` from the same repo
  ([`#L848-L853`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/dlgPackageManager.cpp#L848-L853));
  the Updates view compares versions with `QVersionNumber` only
  ([`#L486-L491`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/dlgPackageManager.cpp#L486-L491)),
  and an update uninstalls the installed copy before installing the downloaded
  one ([`#L771-L790`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/dlgPackageManager.cpp#L771-L790)).
  Lua-side `installPackage()` is also overridden to accept an `http(s)` URL
  ending in `.mpackage`, `.zip`, `.xml`, or `.trigger`, downloading through
  `downloadFile()` and installing after `sysDownloadDone`
  ([`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1441-L1470),
  [`#L1546-L1560`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1546-L1560),
  [`#L1562-L1640`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1562-L1640)).
  Note `downloadFile()` sets no transfer timeout
  ([`#L1562`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1562)).
  There is no configurable repository list, pinned repo revision, or mirror
  policy in this code.
- **Server-pushed packages.** Both GMCP `Client.GUI` (JSON
  `{version,url}` or raw-telnet `<version>\n<url>`) and legacy ATCP
  `Client.GUI` download the offered URL and install it as a package
  ([`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L5553-L5596),
  [`#L5444-L5500`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L5444-L5500),
  [`#L5011-L5060`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L5011-L5060)).
  **It is accepted by default:** `mAcceptServerGUI = true`
  ([`Host.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.h#L1521)).
  There is no confirmation prompt before download/install (only a cancellable
  progress dialog:
  [`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L5414-L5440)),
  and the URL is passed to `QNetworkRequest` with `setNetworkRequestDefaults()`
  (redirect policy, User-Agent, and default TLS config only for `https`)
  ([`MudletApp.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/MudletApp.cpp#L1325-L1335)).
  An install records the server's version/name and raises
  `sysServerGuiInstalled`
  ([`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L2851-L2889));
  a version change triggers an automatic uninstall+download+install unless the
  JSON has `"upgrade": false`
  ([`#L5402-L5412`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L5402-L5412),
  [`#L5477`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L5477)).
  The setting is exposed in Preferences' "Server permissions" card
  ([`dlgProfilePreferences.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/dlgProfilePreferences.cpp#L2066-L2067))
  and via `getConfig`/`setConfig("acceptServerGUI", bool)`
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L10773-L10779),
  [`#L11516-L11522`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L11516-L11522)).
- **Capabilities/sandbox absent at runtime.** Only `config.lua` gets the sandbox
  above. The profile's single Lua state is opened with `luaL_openlibs()`, which
  supplies `io`, `os`, `package`/`require`, `debug`, and `loadstring` to every
  package script
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L7636));
  no later removal of those libraries was found. There is no manifest permission
  model (`fs.read`, `net`, `process`, `secrets`, `gmcp.send`, etc.), no default
  deny, and no per-package isolation; see the lifecycle entry for shared `_G`
  and the `uninstallPackage()` cleanup gaps.
- **Dependencies and trust are metadata only.** `dependencies` is a
  comma-joined string; `Host::packageDependencies()` splits it
  ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5399-L5409))
  and its only consumer is window-ownership attribution in `packagesOfCaller()`
  ([`TLuaInterpreterUI.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterUI.cpp#L138-L186)):
  no dependency check, version constraint, install ordering, or solver.
  No checksum, signature, or archive-hash verification appears in the Package
  Manager, server-package download, or `installPackage()` import paths; HTTPS
  is the only transport check. Repository "website"/"report an issue" links are
  gated only by `installed.author == index.author`
  ([`dlgPackageManager.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/dlgPackageManager.cpp#L1053-L1062);
  rationale in
  [`PackageManagerRepositoryLinksTest.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/test/functional_tests/PackageManagerRepositoryLinksTest.cpp#L21-L29)),
  and metadata is self-asserted and mutable at runtime via
  `setPackageInfo()`/`setModuleInfo()`, which rewrite `config.lua`
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L3767-L3790),
  [`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L4206-L4237)).
  [inference] Author matching is therefore a name-collision filter for UI links,
  not authenticity; a local package can set `author` to match an index entry.

**B-059 — Portability tests and PUC Lua oracle**

- **Native Lua 5.1, not a translated runtime.** Mudlet embeds Lua 5.1.5
  (bundled by default except on Linux without Debian's multiarch layout;
  `USE_BUNDLED_LUA=OFF`/`WITH_BUNDLED_LUA=NO` links system Lua 5.1, and CMake
  requires `Lua 5.1 EXACT`)
  ([`3rdparty/lua51/README.md`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/3rdparty/lua51/README.md#L1-L8),
  [`CMakeLists.txt`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/CMakeLists.txt#L214-L226),
  [`#L334`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/CMakeLists.txt#L334)).
  The bundled copy is patched: CVE-2014-5461 vararg fix, platform `package.path`/
  `cpath` defaults, iOS `os.execute()` behavior, and a **write barrier** added to
  the GC/VM/API so Mudlet can trust cached `matches`/globals assumptions between
  trigger fires
  ([`README.md`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/3rdparty/lua51/README.md#L10-L40)).
- **Cross-platform test suites exist.** 141 `*_spec.lua` Busted specs under
  `src/mudlet-lua/tests` run inside Mudlet (GUI and headless, with Linux/macOS/
  Windows PR matrix jobs:
  [`build-mudlet-pr.yml`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/.github/workflows/build-mudlet-pr.yml#L43-L62)),
  a nightly headless workflow
  ([`headless-lua-tests.yml`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/.github/workflows/headless-lua-tests.yml#L1-L14)),
  and a WASM variant, plus 423 `*Test.cpp` C++/Qt tests in
  `test/functional_tests`. The specs are Mudlet API tests (including portability
  behavior such as DB/encoding/UI differences), not fixtures for translating a
  script language.
- **Absent:** no differential oracle against an external PUC Lua 5.1, no
  fixture-based translation verification, and no cross-client translation layer
  (Mudlet scripts already are Lua 5.1). A source/CI search for PUC/oracle/
  differential found only unrelated fuzzers and test prose. Gotcha: CI's Lua
  5.1.5 install is for the Busted runner, while the app normally links the
  patched bundled Lua; system-Lua builds (and Debian's Lua patches) can differ
  from the embedded copy, so a spec passing in one build does not certify the
  other [inference]. `AUTORUN_BUSTED_TESTS`/`MUDLET_TEST_MODE` details are in
  [`tests/README.md`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/README.md#L82-L110).

**B-060 — Matcher prefilters and multi-pattern optimization**

- **What Mudlet already does.** Trigger kinds are `REGEX_SUBSTRING`,
  `REGEX_PERL`, `REGEX_BEGIN_OF_LINE_SUBSTRING`, `REGEX_EXACT_MATCH`,
  `REGEX_LUA_CODE`, `REGEX_LINE_SPACER`, `REGEX_COLOR_PATTERN`, `REGEX_PROMPT`
  ([`TTrigger.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.h#L56-L63)).
  PCRE2 is compiled with `PCRE2_UTF | PCRE2_UCP | PCRE2_MATCH_INVALID_UTF` and
  JIT-compiled when possible, with fallback to `pcre2_match()`
  ([`TTrigger.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.cpp#L796-L830),
  [`#L1041-L1047`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.cpp#L1041-L1047)).
  `literalOf()` derives mandatory text for substring/start-of-line/exact
  patterns and a required literal from PCRE2 patterns (only when one unambiguous
  run exists); substring uses a custom `TNeedle` rarest-character scan, and
  PERL patterns test the literal (and the line's bigram filter) before calling
  PCRE2
  ([`TTrigger.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.cpp#L392-L427),
  [`#L1066-L1135`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.cpp#L1066-L1135),
  [`#L1484-L1500`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.cpp#L1484-L1500);
  [`TTrigger.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.h#L83-L180)).
  `TBigramFilter` is a 256-bit Bloom summary over adjacent character pairs,
  enabled only after enough substring questions on the previous line
  ([`TTrigger.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.h#L102-L135)).
  `TTriggerPrescan` is a global 2–5-char n-gram index (64K-bit gram and prefix
  filters), filing each trigger under a rarest-looking n-gram and answering
  "could this match?" one-sidedly; below 32 filed triggers the index is disabled
  ([`TTriggerPrescan.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTriggerPrescan.h#L44-L90),
  [`TTriggerPrescan.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTriggerPrescan.cpp#L78-L105),
  [`#L244-L291`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTriggerPrescan.cpp#L244-L291),
  [`TriggerUnit.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TriggerUnit.h#L259)).
  The trigger tree/root walk uses the same index and pinned root snapshots so
  skipped triggers need not be entered; `MUDLET_TREE_INDEX=verify` cross-checks
  skips
  ([`TriggerUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TriggerUnit.cpp#L604-L735),
  [`#L958-L1120`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TriggerUnit.cpp#L958-L1120),
  [`#L475-L483`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TriggerUnit.cpp#L475-L483)).
  `TriggerMatchPool` additionally runs pure-pattern may-fire checks on helper
  threads during line floods (default `threads=0` off; threshold 128 failed
  regex searches/line, flood chunk 8 lines, misses/match 2, sampling 1/32) while
  preserving match order and running effects/Lua on the main thread
  ([`TriggerMatchPool.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TriggerMatchPool.h#L40-L100),
  [`TriggerUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TriggerUnit.cpp#L972-L1133)).
- **Semantics that constrain prefilters.** `TTrigger::match()` keeps the
  per-trigger pattern walk: OR-trigger stops at the first matching pattern,
  multiline AND-trigger tracks state per condition, stay-open/multiline/Lua-code/
  color/prompt/child triggers can act without a line pattern, and the prescan
  skip is one-sided and checked alongside live `mKeepFiring`/`mConditionMap`
  ([`TTrigger.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.cpp#L2028-L2160);
  [`TTrigger.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.h#L428-L480)).
  The bigram/literal prefilters are case-sensitive; a case-insensitive matcher
  would need a matching summary, and the pre-checks are disabled when the line's
  UTF-8 encoding drops text (unpaired surrogate)
  ([`TTrigger.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.h#L96-L101),
  [`TTrigger.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.cpp#L1100-L1102)).
- **Absent:** no Aho-Corasick multi-pattern automaton, no `memchr`-based trigger
  matcher, and no `regex-automata` multi-pattern engine (source search; PCRE2 is
  invoked per candidate pattern). Trigger patterns are not Lua patterns; Lua
  code is an imperative `REGEX_LUA_CODE` condition. Triggers use PCRE2, not
  Qt/lrexlib regex, in the current engine.

**B-062 — Alias fast path / fixed-text alias expansion**

- **Aliases are regex-only PCRE2.** `TAlias` stores one `mRegexCode` and no
  pattern-type enum; it compiles with `PCRE2_UTF | PCRE2_UCP |
  PCRE2_MATCH_INVALID_UTF` and JIT when available
  ([`TAlias.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TAlias.cpp#L90-L275),
  [`#L323-L366`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TAlias.cpp#L323-L366)).
  There is no exact/substring/literal alias kind, no literal precheck, and no
  fast-path index: `AliasUnit::processDataStream()` loops every active root
  alias and calls `TAlias::match()` (PCRE2) on each, without stopping at the
  first match — **all matching aliases fire**
  ([`AliasUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/AliasUnit.cpp#L310-L371)).
  Folders recurse only when active/should-be-active
  ([`TAlias.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TAlias.cpp#L99-L124)).
- **Expansion exists but is not a fast path.** An alias may have a fixed-text
  `Command` field (`mCommand`); `execute()` sends it through `Host::send()`
  before running its Lua script, and if the script is empty no Lua callback runs
  ([`TAlias.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TAlias.cpp#L421-L446)).
  The command text is sent verbatim (no capture interpolation), and
  `Host::send()` runs the full alias pass again, so it can recurse; depth is
  capped at 50 and a runaway stops alias processing and discards remaining
  sibling expansions
  ([`AliasUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/AliasUnit.cpp#L310-L371),
  [`AliasUnit.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/AliasUnit.h#L90)).
  `substitutionLoops()` is a save-time `QRegularExpression` self-match check
  (editor/headless), not a runtime guard
  ([`TAlias.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TAlias.cpp#L478-L488)).
  `expandAlias()` re-enters the alias pass from Lua; `send()` bypasses aliases
  (`dontExpandAliases=true` in `sendRaw`)
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L3827-L3888),
  [`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L2879-L2940)).
  Thus a scriptless fixed-command alias still pays a PCRE2 match and a nested
  alias pass; removing Lua does not remove matching/expansion cost.
- **Preview hot path.** The command line highlights alias matches using
  `AliasUnit::previewMatches()`, which PCRE2-matches every active alias on
  command-line changes (bounded by `pcre2_set_match_limit(100000)`) and caches
  results by command and alias-tree state hash
  ([`AliasUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/AliasUnit.cpp#L387-L419),
  [`AliasUnit.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/AliasUnit.h#L102),
  [`TCommandLine.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TCommandLine.cpp#L248-L270)).
  [inference] Any alias fast path must preserve all-match firing, folder
  activation, match-all capture lists, nested `expandAlias()` depth/reentrancy,
  and preview results; literalizing only exact patterns cannot assume
  first-match semantics.

**B-064 — Observability**

- **Error and debug reporting exists, mostly UI/log based.** Runtime callback
  errors go through `logError()` (error console, plus main console only when
  `mEchoLuaErrors` is on, default `false`) and debug categories
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L6499-L6545),
  [`Host.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.h#L1210));
  `errorc`/`debugc` write to the profile error console
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L2419-L2484),
  headless exposes entries at
  [`THeadlessSession.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/headless/THeadlessSession.cpp#L900-L911)).
  `DebugTools.lua` wraps `printError`/`printDebug` to add the caller's
  scripting line and optional `debug.traceback()` stack (`showTrace`); stack
  traces are not automatic for every `lua_pcall`
  ([`DebugTools.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/DebugTools.lua#L74-L137)).
  Syntax/load errors are located with `pointSyntaxErrorAtScript()`
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L4201-L4242)).
- **Central Debug Console is GUI-toggled with category filters.** `TDebug`
  categories include `Error`, `TriggerMatch`, `TriggerDetail`, `Alias`, `Item`,
  `LuaSuccess`, `LuaWarning`, etc.; master `smDebugMode` is off by default and
  toggled by the editor's Debug action (Ctrl+0)
  ([`TDebug.h`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TDebug.h#L59-L90),
  [`dlgTriggerEditor.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/dlgTriggerEditor.cpp#L1055-L1061),
  [`#L13057-L13063`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/dlgTriggerEditor.cpp#L13057-L13063)).
  Category filter bits, pause, text/item filters, and drop accounting live in
  `TDebug`; enabled categories persist in settings
  ([`TDebug.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TDebug.cpp#L30-L62),
  [`mudlet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet.cpp#L5278-L5281)).
  No Lua API to toggle `smDebugMode` or read the debug console was found.
- **Timing/stats are narrow.** Per-call `QElapsedTimer` values are logged only
  when `LuaSuccess` debug is enabled ("ran without errors in Nms") and are not
  stored or aggregated per script/item
  ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L6291-L6325),
  [`#L6425-L6450`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L6425-L6450)).
  `getProfileStats()` returns counts (triggers/patterns, aliases, timers, keys,
  scripts), app-wide match-pool sampling metrics/verdict, and test-only prescan/
  tree-index counters
  ([`TLuaInterpreterMudletObjects.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterMudletObjects.cpp#L690-L810));
  `getSubsystemMemoryStats()` reports Lua heap and subsystem counts
  ([`#L3397-L3470`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterMudletObjects.cpp#L3397-L3470)).
  `assembleReport()` counts items/active/patterns, **not** per-trigger fires
  ([`TriggerUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TriggerUnit.cpp#L1338-L1356)):
  individual matches are `TDebug::Category::TriggerMatch` log lines rather than
  counters
  ([`TTrigger.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTrigger.cpp#L1512-L1514)).
  No per-script timing API/histogram, trigger match counter, profiler UI, or
  error-counter/quarantine was found.
- **Eval/REPL surface is thin.** The default `run-lua-code` package (preinstalled
  for `*`:
  [`HostManager.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/HostManager.cpp#L295))
  adds alias `^lua (.*)$` that evaluates `return <expr>` or a statement with
  `loadstring()` and `display()`s results
  ([`run-lua-code.xml`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/packages/run-lua-code/run-lua-code.xml#L9-L23)):
  one-shot command-line eval, not a persistent/multiline REPL, with no
  completion or timeout.
  Headless `-e/--exec` runs Lua once after profile load
  (`THeadlessSession::runLua()` → `compileAndExecuteScript()`), while stdin is
  sent to the game as typed input, not evaluated as Lua
  ([`headless/main.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/headless/main.cpp#L814),
  [`#L1234-L1240`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/headless/main.cpp#L1234-L1240),
  [`#L668`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/headless/main.cpp#L668);
  [`THeadlessSession.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/headless/THeadlessSession.cpp#L1633-L1654)).
  The standard `debug` library is available in the main Lua state, so scripts
  can build their own `debug.sethook` profilers [inference]; `getStopWatch*` is
  a user stopwatch API, not script profiling.

**B-096 — Completion gap-fill**

- Between the Completion entry's pin (`cd8c1a6`) and this pin (`ebc7391`), the
  completion algorithm and scripted surface are unchanged:
  `TCommandLineCompletion.cpp/.h` are identical; the only `TCommandLine.cpp`
  change is command-line hint colouring (#13335), and `TLuaInterpreterUI.cpp`
  gained an unrelated file-dialog teardown fix (#13409). The only completion
  Lua functions remain the six word-list suggestion/blacklist add/remove/clear
  functions (`lua-function-list.json`
  [`L3`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/lua-function-list.json#L3),
  [`L44`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/lua-function-list.json#L44),
  [`L428`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/lua-function-list.json#L428);
  registrations
  [`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L8031-L8036)),
  and `handleTabCompletion()` still passes only the line, direction, buffer,
  suggestion set, and blacklist into the fixed C++ `tabComplete()`
  ([`TCommandLine.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TCommandLine.cpp#L1509-L1515),
  [`TCommandLineCompletion.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TCommandLineCompletion.cpp#L34-L112)).
  No scripted provider callback, whole-line/pattern source, slash-command
  completion registry, priority, lock, or timeout mechanism has been added;
  the deferred B-096 items (provider hooks with timeouts/priority/fallback,
  first-word slash-command source) remain absent.

### 2026-12-21 — Queued scripting coverage

Scope: queued items B-066/B-067/B-068/B-082/B-093/B-095 from
[`plan/backlog.md`](../plan/backlog.md); links pinned to `development` @
[`ebc7391`](https://github.com/Mudlet/Mudlet/commit/ebc739162dcea255fb69b6409daf1df4b896750c)
(2026-12-21), same commit as the lifecycle/deferred entries above, whose package
flow, event dispatch and reset details are referenced rather than repeated.

**B-066 — Unload/reload when the source file is deleted or moved**

- **Packages are copied into the profile.** `installPackage()` unpacks into the profile package folder; uninstall removes only that folder, whose name is the identity in `mInstalledPackages` ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L4681-L4698), [`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5639-L5646), [`XMLexport.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/XMLexport.cpp#L619-L623)). A deleted/moved `.mpackage`/XML source does not stop the installed package running or uninstalling.
- **Modules are name-keyed links to a file.** `mInstalledModules` maps name -> `{path, sync flag}`, saved as `filepath`/`zipSync` or `globalSave`/`priority` ([`XMLexport.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/XMLexport.cpp#L625-L644), [`XMLimport.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/XMLimport.cpp#L1259-L1277), [`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L4958-L4962)); `getModulePath()` returns that stored path unchecked ([`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L2040-L2050)). On load `locateModuleFile()` tries the stored path then relocations inside the profile; if still missing, `installModulesList()` warns but keeps the module listed, so imported items can outlive the file ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L946-L987), [`Package_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Package_spec.lua#L2400-L2464)).
- **Missing source: reload refuses, leaves module running; uninstall works.** `reloadModule()` checks `isFile()`/`isReadable()` before uninstalling and returns `nil, "module file '<path>' cannot be read"` with items intact, also while saving ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L1665-L1700), [`Package_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Package_spec.lua#L1825-L1859)). If the file becomes corrupt/unreadable after uninstall starts, the module stays empty; `uninstallModule()` only checks the listing and succeeds with the source gone ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L1710-L1726), [`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L3582-L3594), [`Package_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Package_spec.lua#L1869-L1881)).
- **Gotchas:** there is no per-script-file reload—scripts are profile XML items or `permScript` strings in memory (lifecycle §1-2). Synced modules write XML back toward the stored file/archive on save and console-report failures; a reload deferred during a save returns `true` immediately and reports later failure only on the console ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L1489-L1571), [`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L1679-L1700)).

**B-067 — GMCP support ownership**

- **Client baseline is fixed; packages use Lua `gmod`.** On server `WILL GMCP`, Mudlet sends `Core.Hello` and a fixed `Core.Supports.Set [...]`, then raises `sysProtocolEnabled("GMCP")` ([`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L4213-L4258)); the `DO GMCP` branch replies `WILL` and raises the event without a `Set` ([`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L4630-L4634)). C++ only tracks Discord's support toggle ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L6502-L6529), [`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L734-L764)).
- **`gmod` (`GMCP.lua`) tracks user strings, not packages.** `enableModule(user, module)` sends `Core.Supports.Add` (with dotted prefixes) on the module's first user; `disableModule` sends `Core.Supports.Remove ["module"]` only for the last user. `reenableModules()` listens to `sysProtocolEnabled("GMCP")` and re-adds every registered module, covering sends made before GMCP/connection was up ([`GMCP.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/GMCP.lua#L63-L121), [`LuaGlobal.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/LuaGlobal.lua#L333-L338), [`GMCP_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/GMCP_spec.lua#L39-L103)). `sendGMCP` itself returns `nil, message` while disconnected or GMCP disabled ([`TLuaInterpreterNetworking.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterNetworking.cpp#L393-L402)).
- **No automatic per-package/per-generation ownership.** `registeredUsers`/`registeredModules` are module-local tables in the shared state, not tied to `mPackageName`, uninstall or reload; packages must clean up in their own uninstall handler. Bundled `base-ui` does `pcall(gmod.disableModule, "BaseUI", "Comm.Channel")` and probes `getConnectionInfo()`/`gmcp` on mid-session load because `sysProtocolEnabled` has already passed ([`mudlet-base-ui.xml`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/packages/mudlet-base-ui/mudlet-base-ui.xml#L2222-L2269), [`mudlet-base-ui.xml`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/packages/mudlet-base-ui/mudlet-base-ui.xml#L4139-L4168)).
- **Gotchas:** reload fires `sysSyncUninstallModule` + generic `sysUninstall`, not `sysUninstallModule`, so a handler listening only to the latter misses reloads ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5527-L5552)). `disableModule` drops registration even if `Remove` cannot be sent offline and removes only the exact module, not prefixes `enableModule` added; user strings are unnamespaced and can collide/leak. No per-generation tracking or automatic `Core.Supports.Remove` on unload/reload [`inference`].

**B-068 — `on_unload` / per-script teardown**

- **Teardown is package-level events.** `uninstallPackage()` synchronously raises `sysUninstall(name)`, then `sysUninstallPackage`/`sysUninstallModule`/`sysSyncUninstallModule`/`sysLuaUninstallModule(name)`, before dropping metadata, removing items/handlers or deleting the folder ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5527-L5602), [`Package_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Package_spec.lua#L1089-L1113)); bundled packages use it for handler/timer/GMCP/widget cleanup ([`generic_mapper.xml`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/packages/generic_mapper/generic_mapper.xml#L4873-L4898)).
- **No per-script-item teardown callback.** `TScript::~TScript()` only unregisters its declarative event list and item record; editor delete unregisters/deletes it with no event. Anonymous handlers and globals from its body survive (lifecycle §3-4) ([`TScript.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TScript.cpp#L52-L62), [`EditorDeleteItemCommand.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/EditorDeleteItemCommand.cpp#L393-L408)). `sysExitEvent` covers profile close only ([`TMainConsole.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TMainConsole.cpp#L5007-L5010)).
- **Errors/order/reload:** handlers are `pcall`-contained and logged (lifecycle §3); errors do not cancel uninstall or remaining handlers. `reloadModule()` raises `sysUninstall` + `sysSyncUninstallModule` then reinstalls; failed reinstall leaves the module empty (B-066). A package removing itself during its own install is deferred until install events finish ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L5485-L5503)).
- **Gotcha:** `Host::raiseEvent()` returns immediately during emergency stop, so `sysUninstall*`/connection events are skipped while uninstall still removes items ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L3906-L3910)); `resetProfile()` raises no `sysUninstall*` (lifecycle §5).

**B-082 — Inspecting and clearing globals/variables**

- **No Lua API enumerates or bulk-clears globals.** The function list has only `remember`, `saveVars`, `loadVars` and `resetProfile`—no `getAllVariables`/`deleteAllVariables`/`clearGlobals` ([`lua-function-list.json`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/lua-function-list.json#L366), [`lua-function-list.json`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/lua-function-list.json#L427), [`lua-function-list.json`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/lua-function-list.json#L450), [`lua-function-list.json`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/lua-function-list.json#L471)). Scripts can `pairs(_G)`/assign `nil` themselves, but `_G` holds the Mudlet API, libraries and all package globals in one VM, has a Mudlet metatable (`__call`, lazy `matches`/`multimatches`/`line`), and `hideMudletsVariables()` only hides names from editor/save logic, not scripts ([`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L18-L31), [`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L6094-L6175), [`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L7532-L7561)).
- **Inspection is editor-/profile-centric.** The Variables view lists globals/tables with hidden/function filters and saved/left-out checkboxes; saves write only saved variables plus members riding along in saved tables, subject to hidden/left-out sets ([`dlgTriggerEditor.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/dlgTriggerEditor.cpp#L509-L527), [`VarUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/VarUnit.cpp#L579-L598), [`XMLexport.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/XMLexport.cpp#L831-L900)).
- **`remember`/`saveVars`/`loadVars` is an explicit separate store.** `remember(name)` flags a global; `saveVars()` writes flagged globals via `table.save()` to `SavedVariables.lua`; `loadVars()` `dofile()`s it and assigns every key into `_G` ([`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L275-L354), [`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L504-L514)). Nothing calls them automatically; functions/userdata/coroutines and library tables (including `_G`) are skipped, with no output limit or redaction; `loadVars()` executes the file as Lua code, so the store is code, not data-only [`inference`].
- **Bulk clear = `resetProfile()`; no secret handling.** It closes the Lua state, removes temp items and anonymous handlers, restores profile-saved variables (and saved/left-out/hidden sets), recompiles permanent items and raises `sysLoadEvent(false)`; unsaved globals vanish ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L1855-L1978)). Globals have no secret type/redaction: all scripts can read them and `display()`/`inspect` print them unbounded; saved variables are plain profile XML. Only `getConfig()`'s table dump specially omits `ircPassword` ([`DebugTools.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/DebugTools.lua#L40-L51), [`Other.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/Other.lua#L1685-L1694)).

**B-093 — Connection lifecycle and GMCP-unready hooks**

- **Exact names.** Connection events are `sysConnectionEvent` and `sysDisconnectionEvent` (both no args); there is no `sysConnect`, `sysDisconnect`, `sysConnectionFailed` or `sysGMCPEnabled`/`Disabled` ([`EventNames.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/EventNames.cpp#L44-L159)). GMCP readiness is `sysProtocolEnabled("GMCP")` / `sysProtocolDisabled("GMCP")` (same three events incl. `sysProtocolRejected` cover other protocols) ([`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L7524-L7532)). Query with `host, port, connected = getConnectionInfo()` ([`TLuaInterpreterNetworking.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterNetworking.cpp#L172-L182)).
- **Ordering and failure.** `sysConnectionEvent` fires on TCP connect before telnet negotiation (after legacy `onConnect`), so it is not GMCP-ready ([`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L1607-L1621), [`Networking_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Networking_spec.lua#L3839-L3858)). GMCP-ready arrives later as `sysProtocolEnabled("GMCP")` after `Core.Hello`/`Core.Supports.Set` in the WILL path. A failed dial also emits `sysDisconnectionEvent` (no failure event or error arg; error is console text) ([`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L1200-L1222), [`Networking_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Networking_spec.lua#L229-L253)). Normal disconnect drains input, emits `signal_disconnected`, raises `sysDisconnectionEvent`, then `reset()`s telnet state ([`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L1718-L1783)).
- **GMCP-unready gap and stale table.** `cTelnet::reset()` silently clears `enableGMCP` on disconnect without raising `sysProtocolDisabled("GMCP")`; that event only fires on server refusal/disable or config refusal while negotiating, so scripts must clear ready state on `sysDisconnectionEvent` ([`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L288-L356), [`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L4461-L4465), [`ctelnet.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/ctelnet.cpp#L4796-L4800)). `gmcp` is created once and never cleared on disconnect; values from the last server remain until overwritten, as `base-ui` notes when resetting its own state ([`LuaGlobal.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/LuaGlobal.lua#L19-L36), [`TLuaInterpreter.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreter.cpp#L4875-L4891), [`mudlet-base-ui.xml`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/packages/mudlet-base-ui/mudlet-base-ui.xml#L3736-L3740)). Gotcha: emergency stop suppresses event delivery via `Host::raiseEvent()` (line 3906-3910 above).

**B-095 — Script timers while disconnected**

- **Timers keep running offline.** `tempTimer`/`permTimer` start `TTimer` QTimers with no connection check; `Host::slot_timerFires()` -> `TimerUnit::timerFired()` -> `TTimer::execute()` runs the callback/command unconditionally ([`TLuaInterpreterMudletObjects.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TLuaInterpreterMudletObjects.cpp#L3092-L3145), [`TimerUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TimerUnit.cpp#L298-L351), [`TTimer.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTimer.cpp#L224-L303)). Disconnect starts a 1-minute `purgeTimer` (connect stops it) that only calls `doCleanup()` on units to free deferred temp deletions without incoming lines; it does not stop firing timers ([`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L417-L442), [`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L3779-L3790)).
- **No connection-gated pause/resume.** Timers keep wall-clock/event-loop time across downtime. One-shot temp timers stop and queue cleanup after firing, repeating ones restart via `checkRestart()`, and firing flushes deferred cleanup ([`TTimer.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTimer.cpp#L259-L271), [`TimerUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TimerUnit.cpp#L333-L344)). Manual controls: `disableTimer`/`enableTimer` by name and `killTimer(nameOrId)` for temporary top-level timers only; permanent timers are removed by editor/package uninstall ([`TimerUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TimerUnit.cpp#L453-L474), [`TimerUnit.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TimerUnit.cpp#L516-L549)). GUI emergency stop halts the timer unit (and trigger/alias/key units) and suppresses events; `resetProfile()` removes temp timers and recompiles permanent ones (lifecycle §5) ([`TConsole.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TConsole.cpp#L2168-L2175), [`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L2835-L2860)). Named timers wrap `tempTimer`; `stopNamedTimer` kills it and `resumeNamedTimer` re-registers from scratch (countdown resets) ([`IDManager.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/IDManager.lua#L12-L79), [`IDManager.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/lua/IDManager.lua#L407-L443)).
- **Gotchas:** delays are `[0, 86400)` seconds rounded to ms ([`Other_spec.lua`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/mudlet-lua/tests/Other_spec.lua#L3732-L3755)); a permanent timer's `mCommand` goes through `Host::send()`, whose boolean result is ignored, so an offline command timer fires while the send is lost [`inference`] ([`TTimer.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/TTimer.cpp#L287-L289), [`Host.cpp`](https://github.com/Mudlet/Mudlet/blob/ebc739162dcea255fb69b6409daf1df4b896750c/src/Host.cpp#L2879-L2939)).
