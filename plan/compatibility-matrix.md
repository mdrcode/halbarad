# Terminal Compatibility Matrix

**Status:** active; automated baseline complete, native cells pending manual runs
**Last updated:** 2026-12-06
**Harness plan:** `runbook/headless-harness.md`
**Backlog:** B-012

## Agent command environment

This is the non-interactive shell used by the coding agent. It is **not** the
user's iTerm2/Terminal.app session and says nothing about their terminal.

- Darwin 24.6.0 arm64
- tool shell reports `TERM=dumb`; `TERM_PROGRAM` unset
- kitty 0.51.1 installed; headless hidden mode passes
- tmux 3.8 installed; headless sessions pass
- iTerm2 3.7.3 installed; AppleScript sessions pass
- Terminal.app 2.14 installed; `do script` sessions pass
- Ghostty app installed; AppleScript API present, command-launch probe failed
- WezTerm dropped from scope
- Alacritty not installed
- Bun/Node available
- termless CLI not usable directly via `bunx termless` in this environment

`TERM=dumb` here means the command runner inherited a minimal terminfo entry
with no color/cursor capabilities. It does not prevent kitty from starting a
hidden instance. Termlens is also unaffected: it creates its own PTY and spawns
the app with `TERM=xterm-256color`. Run other native checks from a real
interactive terminal and record the actual `TERM`/`TERM_PROGRAM` values.

## Matrix

Status values: `pass`, `fail`, `unverified`, `unavailable`.

| Target | Backend | Mode | Status | Evidence / notes |
|---|---|---|---|---|
| termlens | `vt100` crate | automated cargo | **pass** | `cargo test --test tui_pty`; 5 flows |
| tmux | tmux screen model | headless socket | **pass** | tmux 3.8: startup, `/stream 2` |
| Kitty | native | headless `--start-as=hidden` | **pass** | kitty 0.51.1: startup, `/stream 2`, masked `/password`; remote `get-text` |
| iTerm2 | native macOS | AppleScript | **pass** | iTerm2 3.7.3: startup, `/stream 2`, masked `/password`; resize 80×25 → 120×38 |
| Terminal.app | native macOS | AppleScript | **pass** | 2.14: startup, `/stream 2` |
| Ghostty | native | AppleScript/GUI | **unverified** | 1.4.0; API exists, command-launch probe failed; no screen-content API |
| Alacritty | native | manual | **unavailable** | cask not installed |
| termless | `xtermjs` | optional Node/Bun | **unverified** | CLI setup needed |
| termless | Ghostty native/WASM | optional native | **unverified** | needs Zig/build or WASM package |
| termless | Alacritty | optional native | **unverified** | needs Rust native binding |
| GNU screen | screen model | headless | **unverified** | installed; detached hardcopy returned empty |
| Windows Terminal | ConPTY | manual/Windows CI | **unverified** | no Windows host |

## Required checks

Run these against every target that claims a result:

1. startup, prompt, and composer
2. typing, cursor movement, history, paste
3. multiline paste and Shift/Alt-Enter newline
4. Shift-arrow selection rendering and replacement
5. `/stream 5000`; history reaches scrollback; dock does not overwrite it
6. resize growth and shrink; dock at new bottom; cursor recovery
7. `/password`; no plaintext on screen
8. OSC 8 link retention; SGR and wide-character rendering
9. `/quit`; raw mode, cursor, and terminal modes restored

## How to run

Automated baseline:

```sh
cargo test --test tui_pty
```

tmux, termless, and native GUI procedures are in
[`runbook/headless-harness.md`](../runbook/headless-harness.md). Record each run by changing
the row status and appending a dated note below.

## Result log

- **2026-12-06** — termlens/vt100 passed startup, normal input, `/stream`,
  masked secret input, multiline paste, resize growth/shrink, and
  character-at-a-time raw input.
- **2026-12-06** — `bunx termless backends` could not determine an executable
  for the `termless` package; native/termless rows remain unverified.
- **2026-12-06** — `tmux` is not installed in this environment; manual command
  plan remains in `runbook/headless-harness.md`.
- **2026-12-06** — kitty 0.51.1 passed headless startup, `/stream 2`, and masked
  `/password` using `--start-as=hidden` and `kitten @` remote control.
- **2026-12-06** — tmux 3.8 passed headless startup and `/stream 2` via an
  isolated `-S` socket.
- **2026-12-06** — iTerm2 3.7.3 passed AppleScript startup, `/stream 2`, masked
  `/password`, and resize 80×25 → 120×38 in disposable windows.
- **2026-12-06** — Terminal.app 2.14 passed `do script` startup and `/stream 2`.
- **2026-12-06** — WezTerm dropped from scope. Ghostty 1.4.0 launched with
  `open -na Ghostty.app`; its AppleScript API is present, but the command-launch
  probe failed and it exposes no screen-content property. Alacritty is not
  installed.
