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
