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
