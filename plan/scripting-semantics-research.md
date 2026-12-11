# Scripting Semantics: Ecosystem Research

**Status:** research; v1 defaults accepted in `plan/scripting-design-v1.md`  
**Last updated:** 2026-12-11  
**Related:** `plan/scripting-design-v1.md`, `plan/scripting-ecosystem-compat.md`

## Question

What do established MUD clients do for:

1. trigger and alias ordering, chaining, captures, and recursion;
2. reentrancy and outbound action ordering;
3. state across reload and restart;
4. GMCP exposure.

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

## V1 defaults

Bias to the simplest deterministic behavior:

1. **Rule order:** registration order within a `ScriptUnit`, then load order across units. No priority, sequence, group tree, or chains.
2. **Triggers:** all enabled single-line literal/glob/regex rules run against the original line. No multiline, filters, `keep_evaluating`, or re-match after suppress/replace. Suppress/replace is display-only.
3. **Aliases:** first matching alias wins; one pass. No recursive alias expansion. `InjectInput` runs the alias pass once and does not invoke local commands. `SendInput` bypasses aliases.
4. **Captures:** 1-based `matches` table; the whole line is a separate argument. Named captures are deferred.
5. **Reentrancy:** callbacks only queue actions. Actions are applied after the current event; no nested engine apply. Script `echo`/`Print` is display-only and does not feed triggers. Triggers registered during a line start on the next line.
6. **State:** reconnect keeps the same VM and live state. `/load` only adds new units; a duplicate canonical path is an error. There is no replacement or reload. Process restart starts fresh. No `store` or disk persistence in v1.
7. **GMCP:** raw `module` and JSON payload string. No parsed table or JSON module in v1; B-061 is the fast follow for `json.decode`.

These defaults deliberately drop Mudlet/MUSHclient/TinTin++ features that have no common semantics. They can be added later without changing the event/action composition.

## Sources

- Mudlet trigger engine: <https://wiki.mudlet.org/w/Manual:Trigger_Engine>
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
- TinTin++ priorities and one-action limitation: <https://github.com/scandum/tintin/blob/master/TODO>, <https://github.com/scandum/tintin/discussions/265>
- TinTin++ GMCP: <https://dunemud.net/tintin/gmcp_setup>
- BlightMud trigger implementation: <https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/trigger.lua>
- BlightMud alias implementation: <https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/alias.lua>
- BlightMud GMCP: <https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/gmcp.lua>
- BlightMud store: <https://github.com/Blightmud/Blightmud/blob/dev/src/lua/store.rs>
