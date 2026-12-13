# Terminal Notifications

**Status:** implemented; macOS v1
**Last updated:** 2026-12-13
**Related:** `plan/backlog.md` B-076, `plan/shell-variables.md`,
`plan/scripting-design-v1.md`

## Goal

Let a Luau script request a desktop notification without owning terminal I/O.

The shell owns the terminal. The script emits an action; the shell chooses the
escape sequence, sanitizes text, and writes it to the terminal.

```text
Luau notify(...)
  -> ScriptAction::Notify
  -> ShellAction::Notify
  -> shell writes OSC
  -> terminal emulator posts a macOS/Linux notification
```

The app never calls macOS notification APIs directly.

## Mechanism

Terminal notifications are out-of-band **OSC** escape sequences written to the
terminal. The terminal emulator parses the sequence and posts a native
notification. On macOS, the user must allow notifications for the terminal app
in System Settings.

Common protocols:

| Protocol | Sequence | Shape | Documented support |
|---|---|---|---|
| OSC 9 | `ESC ] 9 ; message ST` | one message, no title/body split | iTerm2, Kitty legacy, Ghostty, Terminal.app, Warp, VS Code |
| OSC 777 | `ESC ] 777 ; notify ; title ; body ST` | title + body | Ghostty; rxvt-unicode convention |
| OSC 99 | `ESC ] 99 ; metadata ; payload ST` | title, body, urgency, icons, buttons, click/close reports | Kitty; foot |
| OSC 1337 | `ESC ] 1337 ; Notification=... ST` | rich iTerm2 notification | iTerm2 |

`ST` is `ESC \`; many terminals also accept `BEL`.

### OSC 99

Kitty's protocol is chunked and extensible. A title and body can be separate
payloads sharing a notification id:

```text
ESC ] 99 ; i=1234:d=0:p=title ; Title ST
ESC ] 99 ; i=1234:p=body ; Body ST
```

It also supports querying support, updating/closing notifications, urgency,
icons, buttons, sounds, and click/close reports. Plain payloads must be
escape-code-safe UTF-8; base64 is available with `e=1`.

### OSC 777

Ghostty accepts the rxvt-unicode convention:

```text
ESC ] 777 ; notify ; Title ; Body ST
```

OSC 777 is not a notification standard. It is rxvt-unicode's generic Perl
extension namespace; `notify` is one extension convention. Other prefixes are
ignored.

## Compatibility matrix

Legend: **✓** documented/verified, **◐** opt-in or parse-only, **?** unverified,
**—** no documented notification support.

| Terminal | Platform | OSC 9 | OSC 777 | OSC 99 | Focus 1004 | Notes |
|---|---|---|---|---|---|---|
| Kitty | macOS/Linux | ✓ legacy | — | ✓ | ✓ | OSC 99 supports `o=unfocused` / `o=invisible`. |
| Ghostty | macOS/Linux | ✓ | ✓ | ◐ parse-only | ✓ | OSC 99 parsed but not sent as of 1.4.0; OSC 9/777 notifications are withdrawn/suppressed when the surface is focused. |
| iTerm2 | macOS | ✓ | — | — | ✓ | OSC 1337 rich notification also available; profile settings control alerts. |
| Terminal.app | macOS | ✓ | — | — | ✓ | Notification behavior is terminal-defined. |
| Windows Terminal | Windows | — | ◐ | — | ? | Preview 1.26 adds OSC 777, off by default via `compatibility.allowOSC777`; only fires when the tab/window is inactive. OSC 9;4 is progress, not notification. Tracked, not v1-critical. |
| foot | Linux | ? | ✓ | ✓ | ✓ | OSC 99 supports `o=unfocused` / `o=invisible`. |
| WezTerm | cross-platform | ✓ | ✓ | — | ✓ | `notification_handling` can suppress focused pane/tab/window. |
| Konsole | Linux/KDE | ? | ✓ | ? | ✓ | OSC 777 `notify` prefix supported; other prefixes ignored. |
| VTE family | Linux | — | — | — | ✓ | GNOME Terminal, Ptyxis, Tilix, Terminator, xfce4-terminal; use D-Bus. |
| Alacritty | cross-platform | — | — | — | ✓ | No native toast; use D-Bus. |
| xterm | Linux/Unix | — | — | — | ✓ | No native toast; use D-Bus. |
| VS Code / Cursor | cross-platform | — | — | — | ? | xterm.js-based; OSC 9 notifications not implemented in xterm.js. |
| tmux | multiplexer | pass-through | pass-through | pass-through | `focus-events on` | OSC must be wrapped for passthrough; focus reports require tmux support. |
| GNU screen | multiplexer | pass-through | pass-through | pass-through | ? | OSC passthrough is terminal/multiplexer-dependent. |

This matrix is version-sensitive. Record the terminal version and date whenever a
cell changes.

### v1 scope

Mission-critical for v1:

- macOS Kitty: OSC 99 + focus gating.
- macOS Ghostty: OSC 777 + focus gating.
- macOS iTerm2 and Terminal.app: OSC 9 + focus gating.
- OSC 9 fallback for unknown macOS terminals.
- Shell-side background-only policy.

Fast follow, not v1:

- Linux. It is more important than Windows Terminal for terminal-first MUD
  users, but it is not one target. Linux is capability-based:
  - OSC-capable terminals: Kitty, Ghostty, WezTerm, foot, Konsole.
  - VTE-family terminals: no OSC notification escape; use D-Bus.
  - Alacritty/xterm: no native toast; use D-Bus.
  - tmux/screen: passthrough plus focus events.
- B-077 tracks the Linux D-Bus fallback and terminal-specific routing.

Tracked but **not mission-critical** for v1:

- Windows Terminal. It now supports OSC 777 in Preview 1.26, but it is opt-in,
  recent, and its focus-reporting behavior is unverified. MUD players on Windows
  are more likely to use dedicated clients such as Mudlet, MUSHclient, or CMUD
  than Windows Terminal. Keep the matrix current; do not block v1 on it.

Out of scope for v1:

- Linux notification delivery.
- Legacy `conhost`.
- xterm.js-based IDE terminals (VS Code, Cursor) as notification targets.
- Terminal-specific notification filtering or rich UI beyond title/body.

### Linux transport

Linux is split more sharply than macOS:

- **OSC-capable terminals** (Kitty, Ghostty, WezTerm, foot, Konsole) use the
  same OSC path as macOS. WezTerm additionally has `notification_handling` to
  suppress notifications from the focused pane, tab, or window.
- **VTE-family terminals** (GNOME Terminal, Ptyxis, Tilix, Terminator,
  xfce4-terminal) do not expose an arbitrary toast escape. OSC 9 is ConEmu
  progress; OSC 777 maps to shell integration, not a toast. Use
  `org.freedesktop.Notifications` over D-Bus instead.
- **Alacritty and xterm** also lack native toast support; D-Bus is the fallback.
- D-Bus requires a session bus (`DBUS_SESSION_BUS_ADDRESS`) and a notification
  daemon. Minimal WMs may have neither.

The shell can keep the same policy: call `notify`, gate on focus, then choose
OSC or D-Bus based on terminal capability. The D-Bus path is tracked as B-077
and is a fast follow after the macOS v1 slice.

### Matrix checks

- **OSC 9:** run `printf '\033]9;test\033\\'` while the terminal is unfocused.
- **OSC 777:** run `printf '\033]777;notify;Title;Body\033\\'`.
- **OSC 99:** send `ESC ] 99 ; i=test : p=? ; ST` and inspect the response.
- **Focus 1004:** enable with `printf '\033[?1004h'`, switch focus, and inspect
  input for `CSI I` / `CSI O` (for example with `xxd`).
- **Windows Terminal:** enable `compatibility.allowOSC777` for the profile and
  test only while the tab/window is inactive.
- Do not infer notification support from parser support. Ghostty parses OSC 99
  but does not send notifications; xterm.js parses many OSC sequences without
  implementing desktop notifications.

## Why Kitty and Ghostty diverged

### Kitty: OSC 99

- **2019-03-16:** Kitty issue #1474 asked for OSC 9 or OSC 777;notify.
- Kovid rejected OSC 777 as a urxvt-specific extension mechanism. He considered
  OSC 9 more sensible but asked how it should handle subtitles, icons,
  disabling, and extension.
- iTerm2's author confirmed OSC 9 has no subtitles/icons and is very old:
  "if you're going to build something new, it should be more powerful or at
  least have room for extension."
- A terminal-wg specification effort was suggested. It stalled.
- **2020-08-21:** Kitty implemented its proposed **OSC 99** protocol and added
  OSC 9 for backward compatibility.
- **2024-08:** Kitty expanded OSC 99 for `kitten notify`: icons, buttons,
  sounds, close/report events, filtering, and update/close lifecycle. Released
  in Kitty 0.36.0.

Kitty's direction was: build the richer protocol the ecosystem lacked, then
keep OSC 9 as a compatibility path.

### Ghostty: OSC 9 + OSC 777

- **2023-10-03:** Ghostty issue #612 proposed OSC 9 and OSC 777.
- The issue explicitly noted Kitty's OSC 99 but called it "quite a bit more
  complex"; Mitchell Hashimoto questioned whether OSC 99 was worth supporting.
- **2023-11-14:** PR #876 implemented OSC 9 and OSC 777. Notifications were
  macOS-only initially; core plumbing was left for GTK.
- Ghostty used OSC 777 for title/body because it was already a simple,
  established convention. OSC 9 was the broad compatibility fallback.
- **2026-01-27:** PR #10467 added parsing for OSC 99, but explicitly did not
  implement sending notifications.
- **2026-08-21:** The OSC 99 parser merged.
- **2026-10-27:** Ghostty 1.4.0 release notes still describe OSC 99 as
  "Parse (but do not implement)".
- Ghostty issue #5634 remains open for actual OSC 99 notification support.

Ghostty's direction was: ship simple, established protocols first; treat OSC 99
as a parser/compatibility concern until the richer behavior is justified.

### Divergence summary

- Kitty wanted lifecycle and extensibility, found no standard, and defined one.
- Ghostty preferred the existing simple protocols and deferred Kitty's
  chunked/lifecycle protocol.
- OSC 9 is the only documented common denominator between Kitty and Ghostty.
- OSC 777 gives Ghostty title/body.
- OSC 99 gives Kitty title/body and lifecycle, but Ghostty does not send it yet.

## Design for Halbarad

### Implementation shape

- New module: `crates/halbarad-shell/src/notification.rs`.
  Use the noun; `notify` remains the Luau function name.
- The module owns focus state, notification policy, protocol selection,
  sanitization, and OSC construction.
- `NotificationConfig` lives in `config.rs` and exposes:
  ```toml
  [shell.notifications]
  when = "background" # never | background | always
  ```
  Default: `background`. `never` disables notifications; `always` is the
  escape hatch when focus reporting is unavailable or unwanted.
- `ShellState` owns the notification state and calls the renderer directly; no
  separate display bridge module is needed.
- Renderer changes stay small: `PinnedRenderer::write_osc` and focus
  enable/disable in `TerminalGuard`.

### Script API

Implemented:

```lua
notify("You have been poisoned")
notify("MUME", "You have been poisoned")
```

The second argument is optional. `notify` is runtime-only: calls made while a
script is loading are dropped. There is no startup notification queue.

Do **not** expose focus to Luau for v1. `notify` is gated by the shell, so a
script cannot accidentally notify while focused. Exposing `has_focus()` would
require plumbing focus into the script engine and creates a check-then-act race
(`if not has_focus() then notify() end`). Add a focus query later only if a real
script needs conditional non-notification behavior; even then, `notify` should
remain shell-gated.

### Error handling

Policy skips are silent. Unsupported terminals are **not detected**: the
fallback OSC is written and may be ignored. A terminal write failure is a
shell/terminal failure, not a notification error.

Classify outcomes:

| Outcome | User-visible? | Action |
|---|---|---|
| `Skipped(Never)` | No | `tracing::debug!` only |
| `Skipped(Focused)` | No | `tracing::trace!` only |
| `Skipped(UnknownFocus)` | No | `tracing::debug!` only |
| Unsupported terminal | No | Not detected; fallback OSC may be ignored |
| `Failed(Write)` | No in-app fallback | `tracing::warn!` + propagate shell error |
| Permission denied | No | Not detectable; document it |
| Invalid config | Yes | Existing `config failed` notice |

Rules:

- A failed notification must not trigger another notification.
- Do **not** try to render `notification failed: ...` through the transcript after
  a terminal write failure. It uses the same output stream, may fail, and can
  interleave with a partial OSC or mask the original error.
- `Failed(Write)` is treated as a terminal failure: return it from
  `ShellState::apply`. `run_on` exits, `TerminalGuard` restores the terminal, and
  the app prints the fatal error to stderr. Unsupported terminals do not produce
  write errors, so a write error indicates an I/O failure and may leave a partial
  OSC sequence. The next render might still succeed, but the shell cannot safely
  assume the output stream is in a clean state.
- `notify` never returns a delivery error to Luau; it only emits an action.
- `when = "never"`, focused, and unknown-focus skips are expected policy, not
  errors. There is no `Skipped(Unsupported)` outcome.
- A future `Notice`/`Warning` surface can carry nonfatal protocol/config
  warnings, but it still requires a working renderer. It cannot help when the
  terminal write itself is broken.

#### Fatal-write decision

Decision: **keep notification write failures fatal in v1.**

A failed OSC write does not prove the next render will fail. It can be a
transient flush error, `WouldBlock`/`EAGAIN`, or a custom `Terminal` backend that
recovers. However, `write_all` may have written part of the OSC before failing,
leaving the output stream mid-escape-sequence. Continuing with normal render
bytes can corrupt the display or swallow output as OSC payload.

We therefore do not warn-and-continue, retry, or attempt a transcript fallback
through the same stream. We propagate the error, restore the terminal, and print
the fatal error to stderr.

Revisit only with a real renderer-health/recovery design: terminate/reset the
OSC, mark the renderer unhealthy, force a full redraw, and exit if recovery
fails. Unsupported terminals are a separate case: they do not produce write
errors, so this policy is about I/O failure, not unsupported OSC.

### Action path

Add `Notify` to both action enums:

```rust
ScriptAction::Notify { title: Option<String>, body: String }
ShellAction::Notify { title: Option<String>, body: String }
```

The shell writes the sequence through the terminal sink, not through Luau.

### Focus gating

The default is to fire notifications only when the terminal is backgrounded.
`[shell.notifications] when = "always"` overrides this; `never` disables
notifications entirely.

The portable signal is xterm **DECSET 1004** focus reporting:

```text
CSI ? 1004 h    enable
CSI I           terminal gained focus
CSI O           terminal lost focus
CSI ? 1004 l    disable
```

Crossterm already supports this:

- `EnableFocusChange` / `DisableFocusChange`
- `Event::FocusGained` / `Event::FocusLost`

Policy: **assume focused by default**. The shell treats unknown focus as
focused and suppresses `notify` until the terminal asserts `FocusLost`. Any
keypress is evidence of focus. Consequence: terminals that never report focus
will not deliver `background` notifications; `always` is the override.

Caveats:

- tmux requires `focus-events on` to pass reports through.
- Kitty OSC 99 has terminal-side gating: `o=unfocused` suppresses when the
  window/pane has keyboard focus; `o=invisible` suppresses unless it is
  unfocused and not visible. The current implementation does not send
  `o=unfocused`; app-side gating is the only guard. If added, apply it only for
  `background` so `always` still overrides.
- Ghostty OSC 9/777 has no focus metadata. Ghostty currently suppresses or
  withdraws notifications when its surface is focused, but that is terminal
  behavior, not a protocol guarantee. App-side gating is authoritative.
- If focus reporting is unavailable, default to suppressing notifications;
  provide an explicit `always` override.

### Protocol selection

v1:

- Emit **OSC 9** with the body, only when focus is lost.
- If a title is supplied, combine it with the body or use it as the OSC 9
  message. OSC 9 has no title/body split.

Later, with terminal detection:

| Detection | Protocol |
|---|---|
| `KITTY_WINDOW_ID` set, or `TERM` contains `kitty` | OSC 99 |
| `TERM` contains `ghostty`, or `TERM_PROGRAM=ghostty` | OSC 777 |
| `WT_SESSION` set | OSC 777 (Windows Terminal Preview 1.26+, opt-in) |
| otherwise | OSC 9 |

Detection is best-effort. It can fail under SSH, nested multiplexers, or
spoofed environments; OSC 9 is the safe fallback. A config override should be
available if detection is wrong.

### Sanitization

- Strip `ESC`, `BEL`, C0/C1 controls, newlines, and carriage returns.
- Reject or truncate overlong payloads. Kitty caps plain payloads at 2048
  bytes and encoded payloads at 4096 bytes.
- Keep title/body plain text.
- Do not let scripts emit raw escape sequences.

### Terminal details

- macOS notification permission is per terminal app.
- Focus modes can suppress notifications.
- tmux/screen require passthrough wrapping; treat that as a separate capability.
- Kitty OSC 99 supports click/report and close events; Ghostty OSC 9/777 do not.

## Verification

Verified:

- Unit tests cover OSC 9/777/99 construction, sanitization, focus policy
  (`Focused`/`Backgrounded`/`Unknown`), and `ScriptAction::Notify` mapping.
- `PinnedRenderer::write_osc` is unit-tested for exact bytes and a single flush.
- PTY smoke captured the emitted OSC 9 bytes and exited cleanly.
- One real macOS toast was confirmed. The exact terminal/protocol of that run
  was not recorded; the current shell is Kitty (`KITTY_WINDOW_ID` set), so OSC 99
  is the likely path.

Unverified:

- Exact terminal/protocol attribution of the confirmed toast.
- Visual OSC 9 and OSC 777 toasts.
- Controlled Kitty/Ghostty runs with real `FocusGained`/`FocusLost` gating.
- tmux/screen passthrough and `focus-events on`.
- macOS notification permission-denied behavior.
- Linux (B-077).

### Tighter v1 risks

- Focus is assumed by default. Without focus reports, `background` delivers
  nothing; `when = "always"` is the override. If `always` is set, notifications
  fire while focused by design.
- Calling `PinnedRenderer::write_osc` from `ShellState` bypasses the
  `DisplayState` boundary. Acceptable while `PinnedRenderer` is the only
  backend, but a future renderer abstraction may want a display-level method.
- Environment-based protocol selection can misdetect under SSH or tmux. The
  fallback is OSC 9, which works on Kitty and Ghostty but loses title/body.
  There is no protocol override in v1; tracked as B-079.
- No rate limiting or deduplication in v1; tracked as B-080.
- Focus events may not arrive under tmux without `focus-events on`; v1 does not
  claim tmux support.
- Notification write failures are treated as terminal failures because the
  output stream may be mid-OSC. A failed write does not guarantee the next render
  fails, but continuing can corrupt the display. Do not attempt a transcript
  fallback through the same renderer; propagate, restore the terminal, and print
  the fatal error to stderr.
- macOS notification permission is outside the app’s control. A denied
  permission looks like a successful write with no visible notification.

## Open questions

- Detection: environment heuristics (`KITTY_WINDOW_ID`, `TERM`, `TERM_PROGRAM`,
  `WT_SESSION`) vs active OSC 99 support querying? Tracked as B-079.
- Linux D-Bus: `zbus` dependency vs spawning `notify-send`; timeout and
  no-daemon behavior.
- Payload policy: truncate vs reject overlong text; whether to use OSC 99
  base64 for arbitrary UTF-8; default title and app name.
- Notification IDs and lifecycle: v1 one-shot only, or use Kitty IDs for
  update/close/click reports?
- tmux/screen: passthrough wrapping in v1, or explicitly unsupported until a
  later item?
- Windows Terminal: opportunistic `WT_SESSION` -> OSC 777, or skip until focus
  reporting/audience is clearer?
- Click behavior: do we need click-to-focus/report in v1, or only display?

## Sources

- [Kitty desktop notifications](https://sw.kovidgoyal.net/kitty/desktop-notifications)
- [Kitty issue #1474: Support OSC 9 or OSC 777;notify](https://github.com/kovidgoyal/kitty/issues/1474)
- [Kitty issue #7685: Desktop notifications RFC](https://github.com/kovidgoyal/kitty/issues/7685)
- [Ghostty issue #612: Support desktop notifications](https://github.com/ghostty-org/ghostty/issues/612)
- [Ghostty PR #876: Add support for desktop notifications](https://github.com/ghostty-org/ghostty/pull/876)
- [Ghostty issue #5634: OSC 99 style desktop notifications](https://github.com/ghostty-org/ghostty/issues/5634)
- [Ghostty PR #10467: Parse OSC 99](https://github.com/ghostty-org/ghostty/pull/10467)
- [Ghostty OSC 9](https://ghostty.org/docs/vt/osc/9)
- [Ghostty 1.4.0 release notes](https://ghostty.org/docs/install/release-notes/1-4-0)
- [iTerm2 proprietary escape codes](https://iterm2.com/documentation-escape-codes.html)
- [rxvt-unicode OSC 777 reference](https://control-codes.page/osc/rxvt)
- [WezTerm notification handling](https://wezterm.org/config/lua/config/notification_handling.html)
- [foot OSC 99 support](https://codeberg.org/dnkl/foot/pulls/1776)
- [VTE notification behavior investigation](https://github.com/can1357/oh-my-pi/issues/3685)
- [OSC 9/777 support matrix](https://terminfo.dev/extensions/notifications-osc-9)
