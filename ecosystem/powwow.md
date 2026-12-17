---
name: Powwow
website: https://www.hoopajoo.net/projects/powwow.html
source: https://github.com/MUME/powwow
license: GPL-2.0
platforms: [Linux, macOS, FreeBSD, "Windows (WSL2/Cygwin)"]
implementation: C
scripting: "Powwow command language (# commands)"
interface: terminal
---

# Powwow

## Research log

### 2026-12-17 — Initial scaffold

- Terminal client primarily aimed at DikuMUDs; implements a subset of telnet
  and the MUME remote editing protocol (edit texts on the MUD with a local
  editor).
- Descended from `cancan`, itself inspired by TinTin; uses `#` commands,
  aliases, actions, highlights, substitutions, variables, and loadable modules.
- Original author: Massimiliano Ghilardi; hosted by Steve Slaven at
  hoopajoo.net since 2005. The hoopajoo page carries the 1.2.x releases through
  1.2.23 (2021); the `MUME/powwow` repository carries active 2.0.x development.
- Build uses GNU autoconf; dependencies include zlib (MCCP + Unicode names),
  GnuTLS (unless `--disable-tls`), ncurses (unless `--enable-vt100`), optional
  PCRE2 and libgrapheme. Modules are unavailable on Cygwin.
- Optional Qt 6.8+ desktop launcher (`powwow-launcher`) manages MUD definition
  files and opens powwow in a terminal (Windows Terminal, iTerm2, or a configured
  terminal emulator); the core client remains terminal-based.
- Original hoopajoo page also lists Perl and SpiderMonkey plugin variants.

**Source links:** [MUME/powwow](https://github.com/MUME/powwow),
[hoopajoo powwow page](https://www.hoopajoo.net/projects/powwow.html),
[original mirror](https://www.hoopajoo.net/static/powwow-mirror/powwow/index.html),
[MUME client help](https://mume.org/help/clients).
