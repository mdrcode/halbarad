# Terminal Compatibility Matrix

**Status:** active; automated baseline complete, native cells pending manual runs
**Last updated:** 2026-12-06
**Harness plan:** `plan/headless-harness.md`
**Backlog:** B-012

## Current environment

- Darwin 24.6.0 arm64
- `TERM=dumb`; no GUI terminal session
- no `tmux`
- Bun/Node available
- termless CLI not usable directly via `bunx termless` in this environment

## Matrix

Status values: `pass`, `fail`, `unverified`, `unavailable`.

| Target | Backend | Mode | Status | Evidence / notes |
|---|---|---|---|---|
| termlens | `vt100` crate | automated cargo | **pass** | `cargo test --test tui_pty`; 5 flows |
| tmux | tmux screen model | manual | **unavailable** | `tmux` not installed here |
| termless | `xtermjs` | optional Node/Bun | **unverified** | matrix plan ready; CLI setup needed |
| termless | Ghostty native/WASM | optional native | **unverified** | needs Zig/build or WASM package |
| termless | Alacritty | optional native | **unverified** | needs Rust native binding |
| termless | WezTerm | optional native | **unverified** | needs Rust native binding |
| termless | Kitty | optional native | **unverified** | needs installed Kitty + Python |
| iTerm2 | native macOS | manual | **unverified** | no GUI session |
| Terminal.app | native macOS | manual | **unverified** | no GUI session |
| Ghostty | native | manual | **unverified** | not installed |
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
[`plan/headless-harness.md`](headless-harness.md). Record each run by changing
the row status and appending a dated note below.

## Result log

- **2026-12-06** — termlens/vt100 passed startup, normal input, `/stream`,
  masked secret input, multiline paste, resize growth/shrink, and
  character-at-a-time raw input.
- **2026-12-06** — `bunx termless backends` could not determine an executable
  for the `termless` package; native/termless rows remain unverified.
- **2026-12-06** — `tmux` is not installed in this environment; manual command
  plan remains in `plan/headless-harness.md`.
