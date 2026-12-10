# Seams

**Status:** design accepted; pinned dock, ANSI SGR, multiline composer/selection,
editing/history/paste/undo, grapheme-aware display/editing, input completion, GMCP liveness/name chrome, character-at-a-time mode, stream buffering,
scrollable help, resize redraw, generic Telnet shell implemented
**Last updated:** 2026-12-08
**Implementation:** `crates/halbarad-shell`, `crates/halbarad-engine`,
`crates/halbarad-renderer`, `crates/halbarad-input`, `crates/halbarad-telnet`,
`crates/halbarad-connection`
**Related:** `plan/archive/architecture-iter1.md` (AQ-11), `plan/backlog.md`,
`plan/archive/the-spine.md`

## Verdict

Build a **main-screen, scrollback-preserving renderer** directly on crossterm.
Do not use ratatui as the primary shell. The terminal owns the transcript and its
native scrollback; the app owns only a live dock and a small live tail.

The Pi model is the target. It is **not** immediate mode. pi-tui is a retained
component tree with line-level differential rendering. The important distinction
is screen ownership, not retained vs. immediate.

## What the pi screenshots show

- The transcript sits in the terminal’s normal screen/scrollback; there is no
  fullscreen border or app-owned scrollback.
- The composer and status bar are a live dock pinned to the bottom. The composer
  can grow/shrink; finished transcript above it is not overwritten.
- The second screenshot’s tabbed Files/Models/Chat/Git/MCP/SSH/Secrets pane is a
  **dock/HUD or layer**, not transcript history. It consumes live rows. Large
  versions should become a temporary alternate-screen overlay.
- Native terminal selection, search, copy, and scrolling remain available.

## Terminology

- **Main screen / inline mode / native scrollback** — app writes to the normal
  terminal buffer; finished output becomes terminal scrollback.
- **Alternate screen buffer** — app owns a second screen (`smcup`/`rmcup`);
  typically no native scrollback.
- **Immediate-mode rendering** — rebuild and paint the whole frame from state on
  each draw. ratatui is this style. It does not imply a fixed redraw rate.
- **Retained-mode rendering** — persistent component tree with cached render
  output, painted differentially. pi-tui uses this.
- **Raw mode** — input mode only; unrelated to screen ownership.
- **Differential rendering** — compare the new frame/rows to the previous frame
  and rewrite only changed rows.
- **Synchronized output** — `CSI ?2026h`/`CSI ?2026l`, buffering a frame so the
  terminal presents it atomically.
- **Dock** — live bottom chrome (composer, status, help/HUD).
- **Live tail** — active streaming output not yet settled into history.
- **History/commit frontier** — ordered finished rows that have been written to
  native scrollback exactly once.

## Research findings

### pi-tui

Sources:
[pi-tui README](https://github.com/earendil-works/pi/blob/main/packages/tui/README.md),
[pi renderer write-up](https://mariozechner.at/posts/2025-11-30-pi-coding-agent/).

- Two renderers: `TuiMainScreen` (normal buffer, native scrollback) and
  `TuiAltScreen` (fixed viewport, app-owned scrollback).
- The coding agent uses the main screen.
- Retained mode: components are persistent objects with cached `render(width)`
  output.
- Differential rendering: compare rendered lines to the last frame; rewrite only
  what changed. Synchronized output prevents flicker.
- Resize is the hard edge: content above the visible viewport cannot be rewritten.
  pi’s simpler renderer clears/re-renders on width changes.
- The write-up explicitly rejects full-screen ownership for this kind of linear,
  terminal-native application because it loses native scroll/search/selection.

### oh-my-pi

Sources:
[renderer contract](https://github.com/can1357/oh-my-pi/blob/main/docs/tui-core-renderer.md),
[runtime internals](https://github.com/can1357/oh-my-pi/blob/main/docs/tui-runtime-internals.md).

- Three regions: `main` transcript, `dock` live chrome, `layer` overlays.
- Finished nodes retire into terminal scrollback exactly once.
- Explicit history batches, commit frontier, viewport allocation, stable
  streaming heads, replay after display loss/width change, and resize policies.
- Fullscreen is optional; inline is the normal shape. Large overlays use the
  alternate screen temporarily.
- Complexity is real: tall live panels below transcript have clipped rows that
  never reached scrollback ([#12735](https://github.com/can1357/oh-my-pi/issues/12735),
  [#17423](https://github.com/can1357/oh-my-pi/issues/17423)); resize-scrollback
  changes were startup-only ([#20845](https://github.com/can1357/oh-my-pi/issues/20845)).
  Our help pane must not repeat these failures.

### Landscape

Sources:
[How Coding Agents Draw Their Input Box](https://nohzafk.github.io/posts/2026-09-28-how-coding-agents-draw-the-input-box),
[Signature Flicker](https://steipete.me/posts/2025/signature-flicker).

- Claude Code, Gemini CLI, Codex, and pi keep the main screen. Claude/Gemini tried
  or considered alternate screen and moved back.
- Alternate screen buys smoother app-owned redraw but loses native find/selection;
  users notice.
- Codex uses a scroll region plus insert-above (DECSTBM). It preserves scrollback
  but has known Zellij/ConPTY history loss and difficult resize behavior.
  ratatui’s `Viewport::Inline` is the supported form of this design.
- The editor and the renderer are separate problems. Multi-line editing, paste,
  completion, and selection are editor work; flicker/lost history/resize are
  renderer work.

## Architecture

```mermaid
flowchart TB
  Server[Server / AI stream] --> Tail[Live tail]
  Tail -->|settle| History[Transcript history]
  History -->|append once| Scrollback[(Terminal native scrollback)]
  Tail -->|differential| Viewport[Live viewport]
  Dock[Dock: composer, status, help] --> Viewport
  Overlay[Large help/search overlay] --> Alt[(Temporary alternate screen)]
```

### Regions

1. **Transcript/history** — append-only, written once to the main screen.
2. **Live tail** — active streaming output; redrawable; settles into history.
3. **Dock** — composer, status, optional help/HUD; dynamic height.
4. **Layers** — large temporary overlays on the alternate screen.

### Core invariant

**Finished transcript rows must be committed to native scrollback before dock
growth can hide them.** A dock or help pane must never consume live transcript
rows and drop them from both the screen and scrollback.

### App-owned logical transcript

Terminal scrollback is the user-facing history, but it is not queryable by the
app. Keep a logical transcript for AI context, search, persistence, and replay.
The two are related, not identical.

## Options considered

### A. Main-screen differential renderer — recommended

- Retained dock/live-tail rows, line-level diffing, synchronized output.
- Append settled rows above the dock; no alternate screen in normal play.
- Full control over the Pi-like UX.
- More code than ratatui; resize must be designed explicitly.

### B. Main-screen scroll region + insert-above

- Codex design; ratatui inline viewport is a shortcut.
- Risks: mux/ConPTY scrollback loss, cursor artifacts, resize replays.

### C. Alternate-screen TUI

- Simpler redraw and layout; loses native scrollback/find/selection.
- Rejected for normal play; reserved for temporary fullscreen overlays.

### D. Hybrid

- A plus temporary alternate-screen layers for large help/search.
- Likely final shape.

## Input and renderer boundaries

`crates/halbarad-input` owns editable input state and text metrics without
depending on the app, engine, connection, or renderer.

Implemented:

- `Composer` state with Unicode-safe cursor movement, backspace/delete,
  home/end (Home/End and Ctrl-A/Ctrl-E), word movement/deletion,
  delete-to-start/end, clear, and take. It supports logical multiline text,
  line-based up/down, and shift-arrow selection with replacement. Rendering
  wraps each line, preserves the input leader only on the first row, and returns
  a cursor relative to the wrapped rows.
- `InputHistory` with Up/Down and Ctrl-P/Ctrl-N recall, Tab recall for an empty
  draft, draft preservation, and reset-on-record.
- Readline-compatible word editing: Ctrl-W and Alt/Ctrl-Backspace delete left,
  Alt-D and Alt/Ctrl-Delete delete right, and Ctrl/Alt-B/F move by word. Ctrl-Z/Y
  remain undo/redo rather than readline suspend/yank.
- Input completion: shell-supplied local commands plus history words; candidate
  words shorter than three graphemes are skipped, while one-character prefixes
  are allowed. Tab falls back to history only when the composer is empty.
  Tab starts/cycles, Esc cancels, and candidates render right-aligned in the
  top chrome without adding a dock row. Unselected candidates use the muted
  completion template; the selected candidate is underlined.
  Secret and character modes do not complete.
- Grapheme-aware editing and display: cursor movement, deletion, selection,
  masking, width, truncation, and wrapping operate on extended grapheme
  clusters; prompt cells store emoji sequences as one cell.
- Bracketed-paste insertion that preserves line breaks, normalizes carriage
  returns, converts tabs to spaces, and drops other control characters.
- Bounded composer undo/redo with cursor and selection restoration.
- ANSI SGR-aware width, truncation, and wrapping. SGR sequences are zero-width
  and are not split; non-SGR control/escape sequences are stripped. Styled lines
  are reset at their end so color cannot bleed across lines.

`crates/halbarad-renderer` provides rendering primitives behind the concrete
shell. It depends on `halbarad-input` for composer views, cursor geometry, and
text metrics, but not on the app, engine, or connection adapters.

Implemented:

- `Terminal` trait: size, write bytes, flush.
- `CrosstermTerminal` backend using stdout.
- Synchronized-output constants.
- `PinnedRenderer`: fixed bottom dock, row-accounted history, full-screen
  scrolling into native scrollback, dock growth/shrink, explicit resize redraw,
  and absolute cursor placement inside the dock.
- History lines are wrapped into physical rows before accounting, so long
  history lines cannot silently consume dock rows.
- `HelpPane` with wrapping, open/close, viewport scrolling, and scroll clamping;
  the compose path reserves rows for the composer and status before handing the
  remaining height to help.
- `halbarad-shell` owns `TerminalShell`, shell state, prompt tracking, keymap,
  raw character-mode encoding, submission policy, `StreamBuffer`, the
  render/input loop, and the tokio-driven connection loop. `ShellConfig`
  injects input leaders, status, banner, and help templates; the app supplies
  MUD/demo-specific content.
- `halbarad-renderer::DockContent` composes stream, help, chrome rule, composer,
  and status rows, including wrapping, reservation, and cursor placement.
- `DockChrome` renders a configurable horizontal rule with left/center/right
  labels; the app places the live server prompt on the left.
- The shell is generic over `MudConnection`/`MudEngine`, with `ShellAction` as
  the engine-action vocabulary.
- `InMemoryConnection` and `DemoEngine` live in `src/demo.rs`; the demo engine
  owns `/stream` and otherwise delegates to `SessionEngine`.
- The root app supplies `ShellConfig` help/banner text, including `/stream`.
- **2026-12-07** — Split the dock layout into `halbarad-renderer` and extracted
  the shell into `halbarad-shell`; prompt, status, banner, and help are now
  injected via `ShellConfig`.
- `halbarad-engine` owns `SessionEngine`, `ShellAction`, engine events, and the
  `MudEngine` port. `SessionEngine` is a Telnet session engine, not a
  transport-neutral gameplay engine: it consumes `ConnectionEvent` and Telnet
  vocabulary directly. It orchestrates readiness and input policy; prompt/secret
  policy lives in `session/prompt_policy.rs`, GMCP state/lifecycle in
  `session/gmcp_session.rs`, and local commands in `commands.rs`. It sends GMCP
  `Core.KeepAlive` every 60s. Room/chat/game semantics remain future work. A
  second transport is the trigger for protocol-neutral events or a shared
  vocabulary crate.
- `halbarad-telnet` owns the synchronous Telnet protocol core: fragmented IAC
  parsing, option state, NAWS/TTYPE, GMCP/MSDP/MSSP helpers, MCCP2/3, CHARSET,
  prompt assembly, and raw extension delivery. It has no socket or async
  dependency.
- `halbarad-connection` owns `MudConnection` and the async `TelnetConnection`
  adapter. It re-exports the protocol core as `telnet` for existing engine and
  shell imports.
- `ServerOutputBuffer` handles common MUD prompt replacement: bare CR clears the
  prompt, CRLF completes the line, backspace edits, ANSI erase clears, and SGR
  sequences survive. A cell grid supports ANSI cursor movement/overwrite,
  erase-in-line/display, wide characters, and fragmented sequences. Each prompt
  generation is tagged on live prompts and completed lines.
- Root `TelnetConnection` adapts the protocol to async TCP and is the default
  non-memory endpoint.
- `ConnectionEvent` is typed: `Line`, live `ServerPrompt`, generation-tagged
  `ServerLine`, `Charset`, `Ready` from IAC GA, and `Subnegotiation`. GA flushes the partial
  prompt into the live dock above the composer. On submit the live prompt is
  committed by generation; sending a line clears the local prompt so server text
  appended to the old prompt starts a fresh generation. A later completion or
  resend of the same generation is suppressed without string matching. The echo policy is
  `/prompt-echo inline|separate|off`: inline joins prompt and input, separate
  prints the prompt then `> input`, and off prints only `> input`. With no live
  prompt, all policies use `> input`. Secret submissions echo the prompt alone
  unless the policy is off. Ordinary status prompts stay live in the dock.
  Subnegotiations reach the engine. CHARSET (RFC 2066) is negotiated at connect;
  UTF-8 is preferred, with ISO-8859-1 and US-ASCII fallback, and incoming/outgoing
  text is converted at the connection boundary.
- Secure password input: password-shaped prompts or `/password` enter a masked
  composer; Telnet `WILL ECHO` (without SGA) also enters masked mode, and
  `WONT ECHO` restores echo. Submissions bypass transcript, history, undo, and
  prompt history, use `send_secret`, and zeroize composer/line/encoded buffers.
  Demo adapters are silent for secret sends.
- Character-at-a-time ECHO+SGA mode: the composer is hidden and keys, arrows,
  paste, and control characters are sent immediately through the connection.
  Server echo remains terminal-owned.
- Dock growth scrolls finished history off the top before drawing the new dock;
  a dock that would fill the screen is rejected.
- Startup resets the scroll region and clears only the visible screen.
- Byte-level unit tests plus real PTY checks:
  - fixed dock at the bottom under normal content
  - dock growth with tall help and no lost history
  - history appends with the dock present
  - dock shrink and stale-row clearing
  - interactive composer/help/submit with cursor placement
  - multiline paste and submission
  - character-at-a-time ECHO+SGA raw input
  - resize growth/shrink and masked password input

Current limitations: resize redraws the dock at the new bottom and scrolls
history when the dock grows; terminal-owned history reflow remains
terminal-specific. Styling is ANSI SGR plus OSC 8 hyperlink
pass-through; semantic spans and markdown styling are not implemented. The
composer supports multiline editing and in-composer selection; clipboard copy
remains terminal-native. Telnet covers core negotiation, NAWS, TTYPE, GA prompt
flushing, CR/ANSI prompt replacement with
cursor positioning, wide cells, ECHO/SGA state, MCCP2 server-to-client
decompression, MCCP3 client-to-server compression, typed MSDP/MSSP, and raw
extension events; CHARSET is negotiated (RFC 2066) and UTF-8/Latin-1/ASCII
are decoded; MXP/MSP/ZMP and LINEMODE are not implemented. Secure
input masks and zeroizes locally; a server that
ignores ECHO negotiation can still echo secrets. Help is a generic scrolling
line list. Verification is termlens PTY integration plus optional tmux/termless
and manual native-terminal checks as documented in
`runbook/headless-harness.md` and `runbook/compatibility-matrix.md`; native iTerm2,
Terminal.app, tmux/screen, and ConPTY cells remain manual.

Next implementation work lives in `plan/backlog.md`. Current immediate items:

- B-007 stateful engine; room/chat/game semantics still open.
- B-006 extension layers.
- Native compatibility runs tracked in `runbook/compatibility-matrix.md`.

The full oh-my-pi-style `FramePlan`/commit-frontier/elastic-slots protocol is
deferred until the simple spike proves where it breaks.

## Required spike

1. Main screen, raw mode, synchronized output, no alternate screen.
2. Append-only history writer plus dynamic dock.
3. Toggleable help pane that changes dock height.
4. Streaming live tail that settles into scrollback.
5. Resize behavior and cursor anchoring.
6. Verify iTerm2, Terminal.app, tmux, and one multiplexer/Windows path if
   available; check native selection/search/copy and scrollback integrity.
7. Prove a tall help pane cannot lose finished rows.

## Risks / open questions

- Resize: no clean answer on main screen; choose `preserve`, `append`, or
  `rebuild` after spike.
- Cursor anchoring when the user scrolls the terminal; terminals do not report
  scroll position consistently.
- Synchronized output support is uneven; fallback must be flicker-tolerant.
- Multiplexers/ConPTY may treat scroll regions and line operations differently.
- Terminal-native history cannot be rewritten; app must accept terminal-owned
  history after settle.
- Dock growth must commit history first; otherwise rows disappear.
- Main-screen mouse capture must be minimal so native selection remains intact.
- The renderer is not a full TUI framework; do not grow it beyond the dock,
  history, and overlay contract without evidence.

## Sources

- pi-tui: <https://github.com/earendil-works/pi/blob/main/packages/tui/README.md>
- pi write-up: <https://mariozechner.at/posts/2025-11-30-pi-coding-agent/>
- oh-my-pi renderer contract:
  <https://github.com/can1357/oh-my-pi/blob/main/docs/tui-core-renderer.md>
- oh-my-pi runtime internals:
  <https://github.com/can1357/oh-my-pi/blob/main/docs/tui-runtime-internals.md>
- Landscape survey:
  <https://nohzafk.github.io/posts/2026-09-28-how-coding-agents-draw-the-input-box>
- Signature Flicker: <https://steipete.me/posts/2025/signature-flicker>

## Update log

- **2026-12-06** — Accepted main-screen renderer direction; extracted research
  from AQ-11; created renderer crate foundation and spike plan.
- **2026-12-06** — Implemented the first renderer slice: append-only history,
  reflowable live tail, width-aware wrapping, relative live cursor placement,
  synchronized output, unit tests, and PTY smoke examples. PTY checks confirmed
  history reached scrollback, old live rows were cleared, the cursor stayed in
  the composer, help toggled by changing live height, and submitted input
  persisted after the live tail was cleared.
- **2026-12-06** — Implemented `PinnedRenderer`: row-accounted history, a dock
  anchored to the bottom, full-screen scroll into native scrollback, dock
  growth/shrink without overwriting history, and cursor placement inside the
  dock. PTY stress check passed with 18 history rows, a growth to five dock rows,
  three appended rows, and a shrink back to one row; no history was lost and no
  stale dock rows remained.
- **2026-12-06** — Added ANSI SGR-aware text measurement, truncation, and
  wrapping. SGR sequences are preserved and zero-width; other control sequences
  are stripped; styled lines terminate with a reset. The interactive spike now
  uses styled history, help, composer prompt, and status; PTY check passed with
  ANSI sequences present.
- **2026-12-06** — Added `Composer` with Unicode-safe editing and cursor
  rendering; wired left/right/home/end, delete, word operations, Ctrl-U/K, and
  cursor-aware submit into the interactive spike. PTY check inserted at a moved
  cursor and confirmed the edited text reached history.
- **2026-12-06** — Added `InputHistory` with Up/Down recall and draft
  restoration; wired it into the interactive spike. PTY check restored an
  unsubmitted draft after recalling a previous command.
- **2026-12-06** — Added bracketed-paste handling. Pasted multiline text is
  normalized to one logical line before insertion. PTY check pasted a two-line
  payload and submitted it as `hello world`.
- **2026-12-06** — Added `StreamBuffer` and a PTY streaming demo: complete chunks
  settle into history while the partial tail remains in the dock. Added bounded
  composer undo/redo with Ctrl-Z/Ctrl-Y; unit and PTY checks passed.
- **2026-12-06** — Added `HelpPane` with wrapping and viewport scrolling, and
  wired F1 plus PageUp/PageDown into the interactive spike. PTY check scrolled a
  tall help pane while keeping the status dock pinned and history scrolled into
  native scrollback.
- **2026-12-06** — Implemented `TerminalShell` with
  terminal lifecycle guards, render/input loop, dock composition, and in-memory
  connection/echo engine. Root `cargo run` now launches the shell. PTY check
  exercised submit, stream settlement, help, and shutdown.
- **2026-12-06** — Added `/stream <count>` bulk mode for scrollback performance
  testing, capped at 100,000 lines. PTY check generated 5,000 lines in ~0.16s and
  captured all 5,000 from scrollback plus the visible tail.
- **2026-12-06** — Made `TerminalShell` generic over connection/engine, switched
  to a tokio-driven loop, and added a plain-text TCP line adapter with a
  cancellation-safe read buffer. Root CLI selects in-memory or `host:port` TCP.
  PTY checks passed for TCP echo, split-packet reads, local `/stream` bulk mode,
  and shutdown.
- **2026-12-06** — Added the `halbarad-telnet` crate: fragmented codec,
  negotiation state, NAWS, TTYPE, GMCP/TTYPE/NAWS helpers, raw extension events,
  and option vocabulary for common MUD extensions. Added async root
  `TelnetConnection`; at that point Telnet was the default CLI endpoint and
  `tcp://` selected raw lines. PTY checks passed for NAWS, TTYPE IS, GMCP
  negotiation, split packets, line echo, and shutdown. (The raw TCP adapter was
  later removed when the engine became mandatory.)
- **2026-12-06** — Introduced typed `ConnectionEvent`s and IAC GA handling:
  GA flushes a partial MUD prompt into a live dock line and marks the server
  ready; the next complete line clears the prompt. Subnegotiation events now
  reach the engine. PTY check confirmed the prompt stayed out of history.
- **2026-12-06** — Added `ServerOutputBuffer` prompt replacement: bare CR replaces,
  CRLF completes, backspace edits, ANSI erase clears, and SGR is preserved
  across fragmented input. PTY check replaced `HP: 100>` with `HP: 80>` and
  dropped erased prompt garbage.
- **2026-12-06** — Completed cursor-position prompt redraw with a cell grid:
  CSI A/B/C/D/G/H/f, overwrite, erase-in-line/display, SGR cells, wide chars,
  and UTF-8 fragmentation. PTY check edited `ABC` to `AXC` to `ZXC` in place.
- **2026-12-06** — Fixed paging with a bare Enter: submitting an empty line now
  flushes the pending trailing prompt/partial line to history before sending
  CRLF, so the next server chunk starts on a fresh line. PTY check kept
  `trailing text` and `next chunk` separate.
- **2026-12-06** — Added secure password input: prompt detection/`/password`,
  masked composer, no transcript/history/undo, `send_secret`, zeroization, and
  automatic prompt clearing. PTY check confirmed stars only, no secret in raw
  output, clean `Login accepted`, and `password sent` status.
- **2026-12-06** — Wired Telnet ECHO/SGA negotiation into secret mode: accept
  WILL ECHO, emit echo state, mask line-mode server-owned echo, and restore on
  WONT ECHO. PTY check confirmed DO/DONT ECHO, masked input without prompt
  heuristics, and no secret in raw output.
- **2026-12-06** — Replaced `EchoEngine` with stateful `SessionEngine`: readiness,
  ECHO/SGA, password prompts, and GMCP status are engine policy now. Tests
  cover state transitions and narrow prompt detection.
- **2026-12-06** — Added MCCP2 server-to-client decompression: streaming zlib,
  zlib stream-end fallback, DONT on decompression failure, and compression
  status events. MCCP3 is client-to-server and remains queued as B-019.
- **2026-12-06** — Added typed MSDP (scalars/tables/arrays/value lists) and MSSP
  parsing; `SessionEngine` stores decoded extension state and reports summaries.
- **2026-12-06** — Moved local input policy into `SessionEngine`: `/password`,
  `/stream`, `/quit`, normal submissions, and secret submission are engine
  actions. PTY check confirmed echo, stream, masked secret, and quit paths.
- **2026-12-06** — Separated demo behavior from session policy: `/stream`,
  `InMemoryConnection`, and `DemoEngine` now live in `src/demo.rs`; split the
  shell into `actions`, `state`, and `run`, and moved terminal lifecycle and
  character-key encoding into `halbarad-renderer`.
- **2026-12-06** — Added MCCP3 client-to-server compression: handshake, outgoing
  zlib encoder, compressed negotiation/app bytes, and server-requested stop.
  End-to-end TCP test decoded compressed client data on the server side.
- **2026-12-06** — Preserved OSC 8 hyperlinks through wrapping and history
  rendering; other OSC controls remain stripped. Markdown styling remains.
- **2026-12-06** — Added termlens PTY integration tests and documented optional
  tmux/termless/native-GUI harness tiers in `runbook/headless-harness.md`; B-002 is
  complete and B-003 is unblocked.
- **2026-12-06** — Implemented resize redraw: dock reflow at the new size,
  history scrolled before dock growth, cursor clamped, and stale dock rows
  cleared. Termlens tests cover growth and shrink to the new bottom row.
- **2026-12-06** — Added multiline composer and in-composer selection:
  Shift/Alt-Enter and Ctrl-J newline insertion, line-based Home/End/Up/Down,
  shift-arrow selection, selection-aware editing, selection rendering, and
  multiline paste. Termlens covers paste and submission.
- **2026-12-06** — Implemented character-at-a-time ECHO+SGA mode with raw
  `send_bytes`, key/arrow/paste encoding, composer hiding, and an end-to-end
  Telnet test that captures raw client keys.
- **2026-12-06** — Added `runbook/compatibility-matrix.md` with the terminal
  matrix/runbook; termlens vt100 baseline passes, native rows remain manual.
- **2026-12-06** — Fixed password state regression: repeated password prompts no
  longer re-enter secret mode or clear typed input, and a subsequent normal
  prompt exits masked mode. Added an auto-prompt local-Telnet regression test.
- **2026-12-06** — Password prompts now override ECHO+SGA character mode (MUME
  enables both for login), keeping the masked line composer. Character-mode
  cursors anchor to the live prompt instead of the status row.
- **2026-12-06** — Question-shaped and credential prompts are persisted to
  history while ordinary MUD status prompts stay live; repeated prompt repaints
  are deduplicated.
- **2026-12-06** — Overrode prompt-arrival persistence: the current live prompt
  is echoed into history on submit instead. This applies to normal and secret
  submissions.
- **2026-12-06** — Deduplicated an immediately re-sent prompt after submit:
  suppress an exact repeat, trim a repeated prefix, and suppress a completed
  prompt line that duplicates the just-echoed live prompt.
- **2026-12-06** — Changed prompt echo to one line: the live prompt and submitted
  input are joined (`prompt input`); no-prompt submissions keep `> input`.
  Secret submissions echo the prompt alone.
- **2026-12-06** — Replaced string prompt dedupe with transport prompt
  generations. `ServerOutputBuffer` tags prompts and completed lines; the shell
  commits a generation on submit and suppresses only that generation. Added
  `/prompt-echo inline|separate|off` (`PromptEchoPolicy`).
- **2026-12-06** — Added RFC 2066 CHARSET negotiation for MUME and other
  servers: UTF-8 preferred, ISO-8859-1/US-ASCII fallback, decoded at the
  connection boundary; outgoing text uses the negotiated encoding.
- **2026-12-06** — Fixed swallowed appended prompts: sending a line now clears
  the local prompt buffer, so MUME/MMapper text appended to the old prompt
  (`Account password:`) gets a fresh generation and renders instead of being
  suppressed as a committed prompt update.
- **2026-12-07** — Made display, composer editing, masking, and prompt cells
  grapheme-aware; whole-cluster width fixes emoji sequences, variation
  selectors, skin tones, ZWJ families, and flags.
- **2026-12-07** — Added input completion: local commands and history words,
  Tab cycling, Esc cancellation, and a top-chrome candidate carousel.
- **2026-12-07** — Added GMCP Core liveness: negotiation-ready event,
  `Core.KeepAlive`, and typed `Char` chrome.
- **2026-12-07** — Removed GMCP RTT ping: MUME replies on its game-loop tick, so
  the value measures application latency, not network RTT.
- **2026-12-07** — Added `Room.Chars` state: Set/Add/Update/Remove with flags,
  positions, fighting/riding references, and array fields.
- **2026-12-07** — Added `Group` state: Set/Add/Update/Remove, self member lookup,
  and explicit `snared` reading.
- **2026-12-07** — Added Group condition HUD: poison, snared, bashed, blind,
  slept, wound, hungry, and thirsty render on the status row; `waiting` is
  intentionally omitted.
- **2026-12-07** — Added a compact Room.Chars “room:” second status row with
  `H` hidden, target as a no-space name prefix, and Nerd Font fighting markers with `YOU` when fighting you; identical labels fold as `Nx` and sort target → fighting you → fighting → rest.
- **2026-12-07** — Made the live dock order configurable through `DockSlot`;
  row reservation, geometry, and cursor placement are derived from the order.
- **2026-12-07** — Added a GMCP package registry advertising `Core 1` + `Char 1`,
  typed `Char.Vitals`/`Char.StatusVars` decoding, and a configurable vitals HUD.
- **2026-12-07** — Added readline word-editing aliases: Alt/Ctrl-Backspace,
  Alt-D, Alt/Ctrl-Delete, Alt-B/F, and Alt-Left/Right.
- **2026-12-09** — Added GMCP `Room.Info` decoding and template exposure
  (`{room}`, `{area}`, `{terrain}`, `{exits}`, `{room_suffix}`); added dynamic
  `Core.Supports.Add`/`Remove` messages and `/gmcp <module> on|off` lifecycle.
- **2026-12-09** — Reworked completion policy: case-insensitive matching,
  common-prefix extension, history navigation reset on edits, no non-empty
  history fallback, and Esc restoring the original token.
