# Scripting Semantics: Ecosystem Research

> **Archived research record.** The accepted v1 defaults live in
> [scripting design v1](../scripting-design-v1.md) and
> [output mutation](../scripting-output-mutation.md); this document preserves
> the ecosystem comparison and sources that informed them.

**Status:** archived research; v1 decisions implemented
**Last updated:** 2026-12-14
**Related:** `plan/scripting-design-v1.md`, `plan/archive/scripting-ecosystem-compat.md`

## Question

What do established MUD clients do for:

1. trigger and alias ordering, chaining, captures, and recursion;
2. reentrancy and outbound action ordering;
3. state across reload and restart;
4. GMCP exposure;
5. trigger-driven mutation of server output (replace, style, append, gag).

Where there is no strong consensus, v1 should take the simplest behavior.

## Findings

### Trigger and alias ordering

| Client | Trigger behavior | Alias behavior |
|---|---|---|
| **Mudlet** | All active root triggers are walked in tree order. Chains and filters gate child triggers; a filter passes captures instead of the line. A trigger can create another trigger that sees the same line, bounded by lineage limits. | All matching root aliases run. Commands produced by aliases re-enter the alias path; nested expansion is bounded. |
| **MUSHclient** | Triggers are evaluated by `sequence` (lower first). The first match stops evaluation unless `keep_evaluating` is set. `StopEvaluatingTriggers` can stop from script. `repeat` can re-evaluate on the same line. | Aliases also have `sequence` and `keep_evaluating`. Alias output can be sent to the MUD or re-parsed as a command. |
| **TinTin++** | Actions have priorities 0-9. Substitutions run between the low and high priority stages. TinTin++ documents “only allows 1 action triggering per line” as a limitation. Equal priorities sort alphabetically. | Aliases expand command text. TinTin++ explicitly does not check for recursive aliases. |
| **BlightMud** | All triggers in all groups run. There is no priority or stop flag; iteration is over Lua tables with `pairs`, so order is not defined. | All aliases in all groups run; same unordered iteration. |

**Consensus:** none on ordering, multiple matches, chaining, or recursion.

- Ordering is tree order (Mudlet), sequence number (MUSHclient), priority (TinTin++), or undefined (BlightMud).
- Multiple triggers: all (Mudlet, BlightMud) or first-by-default (MUSHclient, TinTin++).
- Multiple aliases: all (Mudlet, BlightMud) or first-by-default (MUSHclient, TinTin++).
- Recursive alias expansion: bounded (Mudlet), opt-in re-parse (MUSHclient), unchecked (TinTin++), and not a defined feature (BlightMud).
- Trigger chains/filters: Mudlet-specific; MUSHclient has `keep_evaluating`/`repeat`; TinTin++ has priority stages; BlightMud has groups only.

### Reentrancy and outbound action ordering

| Client | Behavior |
|---|---|
| **Mudlet** | Commands from scripts re-enter the alias path. Alias expansion is depth-limited. Nested `feedTriggers` and triggers created during a line are bounded by depth, same-line creation, and lineage limits. |
| **MUSHclient** | Triggers/aliases can send commands; `send_to` can queue or send immediately. `keep_evaluating` and `StopEvaluatingTriggers` control the current pass. |
| **TinTin++** | Actions trigger commands; aliases are expanded without a recursion check. The one-action-per-line limitation reduces some reentry. |
| **BlightMud** | `mud.send` marks the line `bypass_script`; `mud.input` sends input with source `script`. Input/output listeners run Lua callbacks. There is no priority or explicit global reentry queue. |

**Consensus:** none. All clients have some path for script-generated input; the guards and ordering differ.

### State across reload and restart

| Client | Behavior |
|---|---|
| **Mudlet** | One Lua interpreter per profile. Variables are runtime state by default; individual variables can be marked for saving, or scripts can use `table.save`/`table.load`. |
| **MUSHclient** | Plugin state is saved to a per-world/per-plugin state file. `save_state="y"` enables automatic saving; `OnPluginSaveState` serializes script variables into MUSHclient variables. |
| **TinTin++** | Command files via `#read`/`#write`; configuration and definitions are manually written and read. No general automatic Lua-state migration. |
| **BlightMud** | `store.session_write`/`session_read` keep in-memory state; `store.disk_write`/`disk_read` persist explicit string keys. Plugins are loaded from `main.lua`; state is not automatically migrated. |

**Consensus:** explicit or opt-in persistence is common; automatic migration of arbitrary script state is not.

### GMCP exposure

| Client | Behavior |
|---|---|
| **Mudlet** | Parsed `gmcp` Lua table (`gmcp.Char.Vitals`, etc.) plus named GMCP events. |
| **MUSHclient** | Raw telnet subnegotiation in `OnPluginTelnetSubnegotiation`; the standard GMCP handler broadcasts the raw payload to plugins. |
| **TinTin++** | Raw `IAC SB GMCP ... IAC SE` events; `%1` is a usable value, `%2` is the JSON string for third-party scripts. |
| **BlightMud** | Raw JSON string per module via `gmcp.receive(module, callback)`; a `json` module is available in Lua. |

**Consensus:** none on parsed versus raw. The common shape is a module name plus a payload; parsed tables are a client convenience.

### Output mutation

Every major client can suppress a line. Text replacement and styling are
common, but the important split is whether later triggers match the original
line or a line already changed by an earlier trigger.

| Client | Suppress | Rewrite text | Style | Mutation / matching model |
|---|---|---|---|---|
| **Mudlet** | `deleteLine` | `replaceLine`, `selectString` + `replace`, `insertText` | `fg`/`bg`/`cecho` | Triggers match the line as arrived; display edits remap spans so captures and later filters stay correct. `deleteLine` is visual only; triggers still fire. |
| **MUSHclient** | `omit_from_output`, `omit_from_log` | No general in-place rewrite; scripts can delete lines or print replacements | Trigger colour/bold/italic/underline, `new_style` | Trigger flags and style changes; first match stops unless `keep_evaluating`, with `sequence` and `repeat`. |
| **TinTin++** | `#gag` | `#substitute` | `#highlight` | Separate action, gag, highlight, and substitution stages; actions have priorities and only one action fires per line. |
| **zMUD / CMUD** | `#gag` current/previous/next lines | `#substitute` | `#color`, `#hilite` | `#substitute` changes the matched text; substituted strings are explicitly not processed by further triggers. |
| **BlightMud** | `Line:gag`, `Line:tts_gag` | `Line:replace` | `Line:tag_color`, ANSI | All triggers run; triggers match the original line; the last replacement wins. `skip_log` is separate from display gag. |
| **TinyFugue** | `/gag` | `/substitute` | `/hilite` | `/substitute` replaces the entire triggering line; lower-priority fall-through triggers match the new text and the original line is lost. |

**Findings**

- **Suppression is universal; rewrite is not.** Mudlet, TinTin++, zMUD, BlightMud, and TinyFugue expose text replacement. MUSHclient primarily exposes style and omit flags, not arbitrary in-place rewriting.
- **Mudlet keeps matching and mutation separate.** The trigger pass matches the arrived text and maps spans onto the current line before highlighting, captures, or filter children. This is the strongest precedent for “match once, mutate the display.”
- **zMUD and TinyFugue show the sequential alternative.** zMUD stops further triggers after substitution; TinyFugue lets lower-priority fall-through triggers match the replacement. Both lose the original line for later stages.
- **BlightMud is last-writer.** All triggers run against the original line; a line object accumulates flags and an optional replacement, and the last replacement wins.
- **Gag is not one concept.** Mudlet `deleteLine` is visual only; MUSHclient separates `omit_from_output` from `omit_from_log`; BlightMud separates display `gag` from `skip_log`. A client must decide whether suppression affects scrollback, logs, diagnostics, or only the live screen.
- **Styling is a separate axis from text.** MUSHclient and TinTin++ expose colour/bold/underline independently of replacement; Mudlet uses cursor/selection edits and style functions; BlightMud carries tag colour and ANSI content on the line.
- **Ordering and composition vary.** Tree order (Mudlet), sequence (MUSHclient), priority (TinTin++, TinyFugue), unordered groups (BlightMud), and no further triggers (zMUD) are all in use.

**Design axes for Halbarad**

1. **Matching domain:** do triggers match the original server line, or the current mutated line? Original-line matching preserves captures and prevents mutation loops; sequential matching enables rewrites but needs re-entry bounds.
2. **Mutation composition:** first writer, last writer, ordered edits, or explicit append/replace operations. Multiple triggers touching the same span need a defined result.
3. **Gag scope:** live display only, scrollback, transcript, log, diagnostics, or some combination.
4. **Line model:** plain `String` is insufficient once style spans, OSC 8 links, wide characters, and partial prompts are involved.
5. **Ordering:** registration order is the current v1 default; mutation needs a stable order even if matching stays unordered.
6. **Prompts and partial lines:** prompt lines, partial chunks, and multi-line matches need separate rules.
7. **Reentrancy:** can a mutation trigger another trigger, or re-feed the mutated line? Mudlet bounds same-line trigger creation; TinyFugue explicitly re-matches lower-priority triggers.
8. **Performance:** match once against the original line, or re-match after every rewrite; span mapping and allocations matter.

**Current Halbarad boundary**

The v1 boundary is implemented in [scripting design v1](../scripting-design-v1.md):
`ScriptEvent` includes decoded server lines/prompts, ticks, and GMCP
data/ready events; `ScriptAction` includes `Print`, `SendInput`, `SendGmcp`,
`Notify`, and `Error`; triggers can mutate the triggering line through the
third `out` callback argument. See
[output mutation](../scripting-output-mutation.md) for the line-local mutation
rules and limits.

## V1 defaults

Bias to the simplest deterministic behavior:

1. **Rule order:** registration order across all loaded scripts. No priority, sequence, group tree, or chains.
2. **Triggers:** all enabled single-line literal/glob/regex rules run against the original line. No multiline, filters, `keep_evaluating`, or re-match.
3. **Aliases:** first matching alias wins; one pass. Alias callbacks emit final lines with `send`/`SendInput`; there is no built-in command expansion layer.
4. **Captures:** 1-based `matches` table; the whole line is a separate argument. Named captures are deferred.
5. **Reentrancy:** callbacks only queue actions. Actions are applied after the current event; no nested engine apply. Script `echo`/`Print` is display-only and does not feed triggers. Triggers registered during a line start on the next line.
6. **State:** reconnect keeps the same VM and live state. `/load` adds scripts;
   `/reload` replaces registrations; `/unload` removes them; `/load` rejects a
   duplicate canonical path. Config `scripts = [...]` loads/reloads through
   `/config`. Globals persist across unload/reload; process restart starts fresh;
   no `store` or disk persistence in v1.
7. **GMCP:** decoded `gmcp` object, raw payload access, and module callbacks. Generic `json.decode`/`json.encode` for non-GMCP data remains a follow-up.
8. **Output mutation:** implemented v1. Triggers can gag, rewrite, append, and
   style the triggering line through the third `out` callback argument; prompt
   mutations are rejected. See [output mutation](../scripting-output-mutation.md).

These defaults deliberately drop Mudlet/MUSHclient/TinTin++ features that have no common semantics. They can be added later without changing the event/action composition.

## Sources

- Mudlet trigger engine: <https://wiki.mudlet.org/w/Manual:Trigger_Engine>
- Mudlet line mutation functions: <https://wiki.mudlet.org/w/Manual:Lua_Functions>
- Mudlet automation execution and span mapping: <https://www.greptile.com/grepository/mudlet/mudlet/docs/automation-entities-and-execution>
- Mudlet alias engine: <https://wiki.mudlet.org/w/Manual:Alias_Engine>
- Mudlet trigger execution source: <https://github.com/Mudlet/Mudlet/blob/development/src/TriggerUnit.cpp>
- Mudlet alias execution source: <https://github.com/Mudlet/Mudlet/blob/development/src/AliasUnit.cpp>
- Mudlet variables and persistence: <https://wiki.mudlet.org/w/Manual:Using_Variables_in_Mudlet>
- MUSHclient triggers: <https://www.gammon.com.au/mushclient/doc/general/triggers.html>
- MUSHclient aliases: <https://www.gammon.com.au/mushclient/doc/general/aliases.html>
- MUSHclient trigger options: <https://www.gammon.com.au/mushclient/functions/SetTriggerOption.html>
- MUSHclient alias options: <https://www.mushclient.com/mushclient/functions/SetAliasOption.html>
- MUSHclient plugin state: <https://mushclient.com/mushclient/functions/SaveState.html>
- TinTin++ tutorial: <https://makrayne.github.io/TinTinTutorial.html>
- TinTin++ action: <https://tintin.mudhalla.net/manual/action.php>
- TinTin++ gag: <https://tintin.mudhalla.net/manual/gag.php>
- TinTin++ substitute: <https://tintin.mudhalla.net/manual/substitute.php>
- TinTin++ highlight: <https://tintin.mudhalla.net/manual/highlight.php>
- TinTin++ priorities and one-action limitation: <https://github.com/scandum/tintin/blob/master/TODO>, <https://github.com/scandum/tintin/discussions/265>
- TinTin++ GMCP: <https://dunemud.net/tintin/gmcp_setup>
- zMUD trigger: <http://www.zuggsoft.com/zmud/help7/TR.htm>
- zMUD gag: <http://www.zuggsoft.com/zmud/help7/GA.htm>
- zMUD substitute: <http://www.zuggsoft.com/zmud/help7/SU.htm>
- zMUD color/highlight: <http://www.zuggsoft.com/zmud/help7/CO.htm>, <http://www.zuggsoft.com/zmud/help7/HI.htm>
- BlightMud trigger implementation: <https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/trigger.lua>
- BlightMud line API: <https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/types/blightmud.d.lua>
- BlightMud output listener application: <https://github.com/Blightmud/Blightmud/blob/dev/src/lua/lua_script.rs>
- BlightMud alias implementation: <https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/alias.lua>
- BlightMud GMCP: <https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/gmcp.lua>
- BlightMud store: <https://github.com/Blightmud/Blightmud/blob/dev/src/lua/store.rs>
- TinyFugue substitute: <http://flaprider.dyndns.org/~hair/tf/commands/substitute.html>
- TinyFugue gag: <http://flaprider.dyndns.org/~hair/tf/commands/gag.html>
