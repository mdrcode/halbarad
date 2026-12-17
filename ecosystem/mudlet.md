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
