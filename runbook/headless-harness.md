# Headless Terminal Harness

**Status:** active
**Related:** B-002, B-003, B-012; `../plan/backlog.md`,
`../plan/architecture.md`, `compatibility-matrix.md`

## Purpose

Test the real binary through a real PTY without requiring a GUI terminal in
normal CI. The harness has four tiers; only tier 1 is a required cargo gate.

## Tier 1 — required: termlens cargo tests

`tests/tui_pty.rs` spawns `CARGO_BIN_EXE_halbarad` in a real PTY, renders output
through a VT emulator, and asserts on the screen.

Run:

```sh
cargo test --test tui_pty
```

Coverage:

- startup and prompt
- normal input and rendered echo
- `stream` output reaching the screen
- masked `/password` input not reaching the rendered screen
- `/quit` exit status
- resize growth/shrink with the dock at the new bottom and history replayed
  from the logical transcript's resize replay window
- multiline paste rendering/submission
- character-at-a-time ECHO+SGA raw key input

Termlens is pinned to `=0.11.12` in `[dev-dependencies]`. It is test-only and
must not enter the runtime dependency graph.

Resize replay re-emits at most `[shell] resize_replay_lines` newest logical
transcript lines (default 5,000), wrapped at the new width; each logical line
may occupy multiple terminal rows, and older retained transcript lines remain
app-owned rather than reappearing after the resize.

What this proves: the binary enters raw mode, reads real terminal input, writes
terminal control sequences, paints the screen, and exits cleanly.

What this does not prove: native iTerm2/Terminal.app behavior, native reflow, or
multiplexer differences. Termlens uses a VT emulator; it is not a GUI terminal.
Termlens deliberately keeps its own copy of scrolled rows across ED 3
(`CSI 3J`), so after a clear-and-replay resize `Screen::full_text()` can include
both pre-replay and replayed history. Assert visible-screen behavior with
`Screen::text()` in PTY tests and verify full scrollback in tmux/Kitty.

## Tier 2 — optional: tmux layout/scrollback check

tmux provides a real PTY and a multiplexer screen model without a GUI. Use it
for dock placement, history/scrollback, and resize/WINCH smoke checks.

Prerequisites: `tmux`, `python3`, built binary (`cargo build`).

Default no-endpoint startup is disconnected. The `stream` checks below use
the local TCP fixture (`runbook/local_fixture.py`) and pass its endpoint as the
positional argument; do not rely on a synthetic endpoint in normal runs.

Run from the repository root:

```sh
python3 runbook/local_fixture.py 4000 &
FIXTURE_PID=$!
trap 'kill "$FIXTURE_PID" 2>/dev/null || true' EXIT
sleep 0.2

SOCK=halbarad-harness
tmux -L "$SOCK" kill-server 2>/dev/null || true
tmux -L "$SOCK" new-session -d -s halbarad -x 100 -y 30 \
  "cd '$PWD' && ./target/debug/halbarad 127.0.0.1:4000"

# Let the first frame settle.
sleep 1

tmux -L "$SOCK" send-keys -t halbarad 'hello' Enter
sleep 0.2
tmux -L "$SOCK" send-keys -t halbarad 'stream 40' Enter
sleep 0.2

# Visible screen and full history.
tmux -L "$SOCK" capture-pane -p -J -t halbarad
tmux -L "$SOCK" capture-pane -p -J -t halbarad -S -

# Resize and inspect again.
tmux -L "$SOCK" resize-window -t halbarad -x 80 -y 24
sleep 0.5
tmux -L "$SOCK" capture-pane -p -J -t halbarad -S -

tmux -L "$SOCK" send-keys -t halbarad '/quit' Enter
tmux -L "$SOCK" kill-server
kill "$FIXTURE_PID" 2>/dev/null || true
trap - EXIT
```

Check:

- composer/dock remains at the bottom after history growth
- `stream 00039` is visible or in history
- resize does not overwrite history
- cursor stays in the composer
- `/password` input renders as masks, not plaintext

Limits: tmux is not iTerm2. It uses its own terminal model and
`tmux-256color`/`screen-256color`; do not treat it as a native-compatibility
result.

## Tier 2b — optional: headless kitty

Kitty can run without a visible window and expose a real terminal through its
remote-control socket.

```sh
cargo build
python3 runbook/local_fixture.py 4000 &
FIXTURE_PID=$!
sleep 0.2
SOCK="/tmp/kitty-halbarad-$$.sock"
LOG="/tmp/kitty-halbarad-$$.log"

kitty --config NONE --start-as=hidden \
  --instance-group halbarad-test-$$ \
  --listen-on="unix:$SOCK" \
  -o allow_remote_control=yes -o input_delay=0 \
  --detach --detached-log="$LOG" \
  env ./target/debug/halbarad 127.0.0.1:4000

kitten @ --to "unix:$SOCK" ls
kitten @ --to "unix:$SOCK" get-text --match id:1
kitten @ --to "unix:$SOCK" send-text --match id:1 'stream 2'
kitten @ --to "unix:$SOCK" send-key --match id:1 enter
kitten @ --to "unix:$SOCK" get-text --match id:1
kitten @ --to "unix:$SOCK" action quit

rm -f "$SOCK" "$LOG"
kill "$FIXTURE_PID" 2>/dev/null || true
```

Use a unique socket and instance group; never attach this to the user's running
kitty. This is optional/manual and not part of `cargo test`.

## Tier 2c — optional: native Ghostty via AppleScript

Ghostty 1.4 exposes a scripting API. Launch a disposable window with a surface
configuration, then capture the screen or scrollback:

`stream 2` below requires the local TCP fixture; start
`python3 runbook/local_fixture.py 4000 &` before running this procedure and
pass `127.0.0.1:4000` as the command argument.

```sh
osascript <<'APPLESCRIPT'
tell application "Ghostty"
  activate
  set cfg to new surface configuration
  set command of cfg to "/absolute/path/to/halbarad 127.0.0.1:4000"
  set initial working directory of cfg to "/absolute/path/to/repo"
  set wait after command of cfg to true
  set w to new window with configuration cfg
  delay 1.5
  set t to focused terminal of selected tab of w
  input text "stream 2" to t
  send key "enter" to t
  delay 1
  perform action "write_screen_file:copy" on t
end tell
APPLESCRIPT
pbpaste  # path to the captured file
```

`write_screen_file:copy` captures the visible screen; use
`write_scrollback_file:copy` for history. Both put a temporary file path on the
clipboard, so save and restore the clipboard if needed. Close the disposable
window by id:

```sh
osascript -e 'tell application "Ghostty" to close window (first window whose id is "window-…")'
```

Do not rely on `open -na Ghostty.app --args -e …`; the surface-configuration
route above is the one that works here.

## Tier 3 — compatibility matrix: termless

Use termless when validating B-012 across emulator engines. This is optional and
nightly/release-oriented; it is not a required PR gate.

Prerequisites: Bun or Node, plus any native backend toolchain.

Suggested flow:

```sh
bunx termless backends
bunx termless doctor
```

Start with the zero-dependency `xtermjs` backend. Add native backends only where
they answer a real question:

- `xtermjs` — default screen/reflow baseline
- `ghostty-native` — modern parser, reflow
- `alacritty` — Rust emulator/reflow cross-check
- `kitty` — only when testing Kitty keyboard/graphics
- `peekaboo` — macOS actual-window automation, optional and slow

Test the same short flows as tier 1 plus:

- resize at 80×24 → 120×40 and back
- history/scrollback after resize
- wide characters and OSC 8 links
- color/SGR survival
- synchronized-update frames

Record results in `compatibility-matrix.md` before release.

## Tier 4 — manual native terminal smoke

Run before releases or after renderer/terminal changes. These are intentionally
manual because GUI automation is brittle and often needs accessibility
permissions.

Use the local TCP fixture (`python3 runbook/local_fixture.py 4000`) with
`127.0.0.1:4000` as the endpoint for the `stream` checks below.

Checklist for iTerm2, Terminal.app, one Linux terminal, and one Windows
Terminal/ConPTY path:

- startup has a fixed dock and a working composer
- typing, editing, history, and paste work
- `stream 5000` keeps history and does not overwrite the dock
- resize while the dock is tall
- `/password` masks input; no secret appears in the visible transcript
- colors, wide characters, and OSC 8 links render
- `/quit` restores the terminal mode and cursor

Optional macOS actual-window automation: termless `peekaboo` backend. Requires
accessibility permissions and a GUI session; do not add it to required CI.

## Known gaps

- Termlens' VT emulator does not model native terminal reflow.
- tmux normalizes some terminal behavior and has its own `TERM`.
- Native iTerm2/Terminal.app automation is not part of the required suite.
- ConPTY behavior must be validated on Windows; macOS tests cannot substitute.
