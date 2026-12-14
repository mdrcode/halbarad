# Seams

**Status:** design accepted; pinned dock, ANSI SGR, multiline composer/selection,
editing/history/paste/undo, grapheme-aware display/editing, input completion, GMCP liveness/name chrome, character-at-a-time mode, stream buffering,
scrollable help, resize redraw, generic Telnet shell implemented
**Last updated:** 2026-12-12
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
app. Keep a logical transcript for AI context, search, diagnostics, and replay.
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
- Input completion: case-insensitive local-command and history-word candidates,
  common-prefix extension, Tab cycling, four-grapheme auto-preview, and Esc
  restoring the original token. History navigation resets on edits. Candidates
  render right-aligned in the top chrome without adding a dock row; the selected
  candidate is underlined. Secret and character modes do not complete. See
  `plan/input-completion.md`.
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
  injects dock content rows, input leaders, banner, and help templates; the app
  supplies MUD/demo-specific content.
- `halbarad-renderer::DockContent` composes stream, help, content rows,
  composer, and input, including wrapping, reservation, and cursor placement.
- `DockLayout` holds `content1` through `content4`; each `ContentRow` has
  `fill`, `base_style`, `left`, `center`, `right`, and `hide_if_empty`. The app
  places the live server prompt in `content1.left` and completion in
  `content1.right`.
- `halbarad-shell` consumes presentation-only `ShellAction`s and owns
  `Notice`/`NoticeLevel`; it depends on `halbarad-connection` for shared
  protocol/status vocabulary, not on `halbarad-engine`. `ShellState::apply`
  stays display/input state only. Engine/script semantic notice actions are
  translated by the app into shell notices.
- The app translates `EngineAction` to `ShellAction`, routes outbound
  `EngineAction::SubmitInput`/`SendGmcp` to the connection, and owns quit and
  reload outcomes. Every engine action batch goes through this one dispatcher.
- `InMemoryConnection` lives in `src/demo.rs`; it is a fake server that
  recognizes `stream [count]` as ordinary input and emits line/chunk events.
  The shell does not own demo commands.
- The root app supplies `ShellConfig` help/banner text; demo commands are not
  advertised in the shell.
- `halbarad-engine` owns `SessionEngine`, `EngineAction`, engine events, and the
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
- GMCP is state-only: Core handshake/liveness, typed `Char`, `Room`, `Room.Chars`,
  `Group`, and `Comm.Channel` state, dynamic `Core.Supports.Add/Remove`, and a
  `WONT GMCP` reset. The shell no longer formats GMCP; Lua providers bind
  globals to surfaces. GMCP RTT ping is intentionally absent:
  MUME replies on its game-loop tick, so the value measures application latency,
  not network RTT. `Comm.Channel.Text` is parsed but deliberately not rendered;
  room data is textual/status only, with no mapping. See `plan/archive/gmcp-dock.md` and
  backlog B-026–B-041.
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

Next implementation work lives in `plan/backlog.md`. Current open items:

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
