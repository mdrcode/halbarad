---
name: TinTin++
website: https://tintin.mudhalla.net/
source: https://github.com/scandum/tintin
license: LGPL-2.1
platforms: [Linux, macOS, Windows, Android, iOS]
implementation: C
scripting: TINTIN command language
interface: terminal
---

# TinTin++

## Research log

### 2026-12-17 — Initial scaffold

Seeded from the archived ecosystem survey in
[scripting-semantics-research.md](../plan/archive/scripting-semantics-research.md)
and
[scripting-ecosystem-compat.md](../plan/archive/scripting-ecosystem-compat.md).

- Console MUD client (aka `tt++`) built around its own `#` command language,
  not Lua. Definitions live in command files loaded with `#read`/`#write`.
- Actions/triggers use priorities 0–9 and PCRE2; equal priorities sort
  alphabetically. The manual documents a limitation of only one action firing
  per line. Substitutions run between low- and high-priority stages.
- Aliases expand command text; recursion is explicitly not checked.
- Output mutation is split across separate action, gag, highlight, and
  substitution stages.
- GMCP arrives as raw telnet subnegotiation events; scripts can access raw
  values/JSON rather than a pre-parsed client object.
- Archived performance finding: PCRE2 dominated a 200k-line trigger workload;
  enabling PCRE2 JIT for cached patterns improved trigger-heavy runtime by ~31%,
  while enabling it for one-shot `#regexp`/`#replace` made those ~34% slower.
- Official page lists Android/iOS support via Termux/iSH; Windows port is
  WinTin++.

**Source links:** [Manual](https://tintin.mudhalla.net/manual),
[PCRE manual](https://tintin.mudhalla.net/manual/pcre.php),
[Action](https://tintin.mudhalla.net/manual/action.php),
[Substitute](https://tintin.mudhalla.net/manual/substitute.php),
[GMCP notes](https://dunemud.net/tintin/gmcp_setup).
