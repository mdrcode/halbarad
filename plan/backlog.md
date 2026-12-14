# Backlog

**Status:** active source of truth for planned implementation work
**Last updated:** 2026-12-14
**Related:** `plan/archive/the-spine.md`, `plan/seams.md`,
`plan/archive/architecture-iter1.md`, `plan/archive/architecture-iter2.md`,
`plan/archive/gmcp-dock.md`, `plan/input-completion.md`, `plan/diagnostics.md`

This is the consolidated work list. Design documents remain authoritative for
architecture and rationale; this file owns priority, status, and dependencies.

Status values: `next`, `active`, `blocked`, `queued`, `done`, `deferred`.
Priority: `P0` immediate, `P1` near-term, `P2` later.

## Scope boundaries

- **Full mapping is out of scope for the initial Halbarad release.** No room
  graph, pathfinding, map rendering, or map-data ownership. MMapper remains the
  external mapper through its proxy connection.
- GMCP `Room`, `Room.Chars`, and `Room.Known` may still be decoded where they
  provide textual/status utility (room name, area, terrain, exits, occupants,
  door state); they are not a mandate to build a mapper.
- `Client.Map` is not a Halbarad mapping feature.

| ID | Item | Status | Priority | Depends on | Notes |
|---|---|---|---|---|---|
| B-048 | App storage inventory and platform paths | queued | P2 | B-044 | Document all persisted app data and where it lives: diagnostics SQLite tables and WAL/SHM files, telemetry logs, configuration, future raw/semantic/frame journals, and any other caches. Include macOS/Linux/Windows default directories, `HALBARAD_STATE_DIR` and related overrides, permissions, retention, and a data-classification/secret review across the whole app. |
| B-047 | Diagnostics: headless logical replay | done | P2 | B-044 | Read-only CLI/library replay of a stored session: list/latest, canonical transcript via `ServerOutputBuffer`, event/JSON output, and engine state/actions via `SessionEngine`. No TUI, terminal geometry, or raw wire replay. |
| B-055 | Diagnostics: recorded TUI session playback | deferred | P2 | B-056 | Read-only TUI playback from recorded post-engine output, not by re-running the current engine. Use recorded config/geometry where available; no live input, no raw wire replay. "95% accuracy" is a figurative/abstract goal, not a hard metric. |
| B-056 | Diagnostics: semantic/app event journal | deferred | P2 | B-044 | Record post-engine display events in a separate journal: `ShellAction`s, engine state snapshots, resize/config context, and journal/renderer versions. This is the prerequisite for historical TUI playback and must not re-use `protocol_logical` as an output log. |
| B-057 | Diagnostics: frame journal | deferred | P2 | B-044 | Optional rendered-frame or ANSI-output journal for near-exact historical TUI playback. Larger than the semantic journal; use only if semantic playback is insufficient. |
| B-001 | Common MUD prompt replacement | done | P0 | — | `\r`, CRLF, backspace, ANSI erase, SGR, fragmented sequences. |
| B-013 | ANSI cursor-position prompt redraw | done | P1 | B-001 | Cell grid, CSI A/B/C/D/G/H/f, overwrite, erase, wide chars. |
| B-014 | Bare-enter flush of trailing partial line | done | P0 | — | Empty submit commits the pending prompt line before sending CRLF. |
| B-015 | Secure masked password input | done | P0 | — | Auto/`/password`, masked composer, no history/transcript, secret send path, zeroization; repeated prompts idempotent, normal prompts exit masking, and submit echoes prompt+input inline (prompt alone for secrets). |
| B-016 | Telnet ECHO-driven secret mode | done | P0 | B-015 | Accept WILL ECHO, emit echo/SGA state, mask line-mode server-owned echo, restore on WONT ECHO. |
| B-017 | Character-at-a-time ECHO+SGA mode | done | P1 | B-016 | Raw key send path, composer hidden, key/arrow/paste encoding, termlens ECHO+SGA test; password prompts override character mode. |
| B-021 | Prompt generations and echo policy | done | P1 | B-015 | `ServerOutputBuffer` tags live prompts and completed lines; shell suppresses only the committed generation; `/prompt-echo inline\|separate\|off`. |
| B-002 | Headless real-terminal test harness | done | P0 | — | Termlens PTY integration tests; tmux/termless/native-GUI plan in `runbook/headless-harness.md`. |
| B-003 | Renderer resize policy and cursor anchoring | done | P1 | B-002 | Bottom-anchored dock redraw; history scrolled before dock growth; cursor clamped; termlens resize tests. |
| B-004 | MCCP2 decompression | done | P1 | — | Server-to-client zlib stream with stream-end fallback; MCCP3 is client-to-server and tracked separately. |
| B-019 | MCCP3 client-to-server compression | done | P2 | B-004 | Compresses all outgoing Telnet bytes after handshake; server-requested stop supported; no UI-initiated Z_FINISH. |
| B-005 | Typed MSDP/MSSP decoding | done | P1 | — | MSDP scalars/tables/arrays/value lists and MSSP repeated variables; `SessionEngine` stores decoded state. |
| B-026 | GMCP Core handshake and Goodbye | done | P1 | — | Client sends spec-shaped `Core.Hello` and `Core.Supports.Set ["Core 1"]`; server `Core.Goodbye` is decoded and shown. |
| B-027 | GMCP Core liveness | done | P2 | B-026 | Engine sends `Core.KeepAlive` every 60s. GMCP RTT ping was removed: MUME replies on its game-loop tick, so app RTT is not network latency. |
| B-028 | GMCP dynamic support lists | done | P2 | B-026 | `Core.Supports.Add`/`Remove` wire messages, per-module enable/disable lifecycle, and `/gmcp <module> on\|off`; disabled modules clear their state and ignore traffic. |
| B-029 | GMCP gameplay packages | done | P1 | B-028 | `Char`, `Room`, `Room.Chars`, and `Group` state are decoded. `Room.Info` exposes name/area/terrain/exits via title and room-row template placeholders. Group conditions and `Comm.Channel` are surfaced as before. See [GMCP dock plan](archive/gmcp-dock.md). |
| B-030 | Extract input model from renderer | done | P2 | — | `halbarad-input` owns `Composer`, `ComposerView`, `InputHistory`, `LiveCursor`, and text metrics; renderer and shell consume it without a cycle. |
| B-031 | Move raw key encoding into shell | done | P2 | B-030 | `character_input` now lives beside `keymap`; renderer no longer exports terminal key bytes. |
| B-032 | Split ShellState by responsibility | done | P2 | B-031 | `ShellState` now groups `InputState` and `DisplayState`; prompt tracking lives in `prompt.rs`, ready for completion work. |
| B-033 | Type engine-to-shell presentation actions | done | P2 | — | `ShellAction::Status` carries `StatusEvent`; shell formats protocol/transport statuses and owns user-facing wording. |
| B-034 | Decide legacy Renderer and StreamBuffer ownership | done | P2 | B-030 | Retired the unused `Renderer` and moved `StreamBuffer` into shell; renderer now owns only production drawing primitives. |
| B-035 | Compound input and history recall | done | P2 | B-030 | Semicolon-delimited commands preserve joined history; Tab plus Ctrl-P/N provide backward recall. |
| B-036 | Input completion | done | P1 | B-023 | Case-insensitive token completion over local commands and history words, with common-prefix extension, Tab cycling, four-grapheme auto-preview, and history-safe invalidation. See [input completion plan](input-completion.md). |
| B-038 | Configurable keymaps | done | P2 | B-031 | Data-driven `[shell.keys]` bindings for edit, history, submit, and navigation actions; defaults remain in Rust. |
| B-039 | Reverse history search | queued | P2 | B-035 | Readline-style Ctrl-R incremental search with match rendering and accept/cancel. |
| B-040 | GMCP disable lifecycle | done | P2 | B-028 | `WONT GMCP` emits `GmcpDisabled`; engine stops keepalive, clears GMCP-owned state and channel enablements, and emits empty snapshots so the dock blanks naturally. Re-enable re-handshakes and re-enables channels. |
| B-041 | GMCP `Comm.Channel` | done | P2 | B-028 | Advertises/decodes `Comm.Channel` and enables all advertised channels. `Comm.Channel.Text` is parsed but deliberately not rendered; a live duplicate-output check precedes any chat surface. See [GMCP dock plan](archive/gmcp-dock.md#commchannel). |
| B-042 | Architecture review follow-ups | done | P2 | — | AR-1, AR-4, AR-5, and AR-6 implemented; AR-2/AR-3 closed as documentation and boundary decisions. GMCP state is snapshotted, local commands and GMCP packages have shared registries, dock order is validated, Telnet options no longer cross into the shell, and the engine is documented as a Telnet session engine rather than a transport abstraction. No further code change is planned until a second transport or engine consumer lands. |
| B-043 | Split shell state responsibilities | done | P2 | — | Iteration 3 complete: `chrome.rs`, `submit.rs`, `state/input.rs`, `state/display.rs`, `session/gmcp_session.rs`, and `session/prompt_policy.rs` extracted. `ShellState` and `SessionEngine` are now orchestration layers. See [architecture iteration 3](archive/architecture-iter3.md). |
| B-044 | Diagnostics: logical protocol journal | done | P1 | — | `halbarad-diagnostics` crate with SQLite/SeaORM, per-connection sessions, `ProtocolLogicalJournal`, no-op journaling, SeaORM reads, and configurable retention (default 7 days/100 sessions). See [diagnostics plan](diagnostics.md). |
| B-045 | Diagnostics: raw protocol journal | deferred | P2 | B-044 | Opt-in socket-boundary raw bytes for exact wire replay and low-level protocol debugging; not part of the default logical journal path. |
| B-046 | Structured outbound Telnet frames | done | P2 | B-044 | Emit semantic outbound frames from `TelnetSession` instead of only encoded `Send` bytes, removing diagnostics re-parsing and improving protocol observability. |
| B-049 | Diagnostics: isolate runtime and schedule maintenance | done | P2 | B-044 | Move migrations, writer, and prune work off the UI thread/runtime. Schedule prune after startup, expose readiness/health status, and add migration upgrade/rollback tests for expensive schema changes. |
| B-050 | Diagnostics: zero-copy typed emission path | done | P2 | B-044 | Replace main-thread JSON/ANSI/preview work and payload copies with owned `Bytes` payloads and typed meta enums; move formatting, ANSI stripping, GMCP parsing, and frame parsing into the worker. See [performance assessment](diagnostics-performance.md). |
| B-051 | Diagnostics: batch writer and single-pass serialization | done | P2 | B-050 | Use `insert_many` for event batches, serialize meta once, and remove queue-size JSON serialization. Measure writer throughput before/after. |
| B-052 | Diagnostics: overhead benchmarks and instrumentation | done | P2 | B-044 | Add emission allocation/timing benchmarks, writer throughput benchmarks, queue-overflow tests, and UI frame-time measurements under diagnostics load. |
| B-053 | Test: consolidate performance harnesses | done | P2 | — | Move the render PTY benchmark and diagnostics throughput benchmark into the shared `tests/perf` target; update the perf runbook. |
| B-071 | Test: isolate PTY diagnostics from production state | done | P1 | B-002, B-044 | TUI/PTY tests inherit the default `HALBARAD_STATE_DIR` and diagnostics enabled, so every spawned app journaled a loopback session into the production DB. The default TUI builder now uses a shared temp state dir with `HALBARAD_DIAGNOSTICS=0`; perf harnesses disable diagnostics; diagnostics-specific tests keep their own temp state. Regression test asserts the default harness creates no diagnostics DB. |
| B-054 | Observability: audit tracing for warnings and errors | queued | P2 | — | Audit fallible paths for swallowed errors and missing `tracing::warn!`/`tracing::error!`: ignored `Result`s, background task failures, config/database startup failures, and degraded paths. Log at the source; callers need not inspect every status. Avoid per-event or expected-condition noise. |
| B-058 | Scripting: package management | deferred | P2 | v1 scripting | Manifest, dependency resolution, install/update/remove, import adapters, repository policy, and the capability model: `fs.read`, `fs.write`, `net`, `process`, `clipboard`, `secrets`, `gmcp.send`, default-deny permissions, and package trust/signatures. Explicitly out of the initial scripting release. |
| B-059 | Scripting: portability tests and PUC Lua oracle | deferred | P2 | v1 scripting | Deferred out of v1. Future fixture-based translation verification, differential tests against PUC Lua 5.1, and portability reporting. Do not add PUC Lua to the v1 runtime. |
| B-060 | Scripting: matcher prefilters and multi-pattern optimization | deferred | P2 | v1 matcher | Fast-follow only if benchmarks justify it: literal/first-byte index, `aho-corasick`, `memchr`, and `regex-automata` multi-pattern matching. v1 starts with plain Rust `regex`. |
| B-061 | Scripting: GMCP JSON decode | done | P2 | v1 scripting | Decoded GMCP object plus raw payload access, module callbacks, and register/unregister. Generic `json.decode`/`json.encode` for non-GMCP data remains a separate follow-up. |
| B-062 | Scripting: Lua-free alias fast path | deferred | P2 | v1 scripting | Future performance optimization: let aliases with fixed-text expansions skip Luau invocation. Preserve registration order, first-match semantics, captures, and Lua-backed aliases. Benchmark before implementing. |
| B-063 | Scripting: output suppression and replacement | done | P2 | v1 scripting | Implemented from [output mutation](scripting-output-mutation.md): original-line matching; all triggers run; major gag (absorbing) and rewrite (last-wins); minor appends and style spans; prompt mutations rejected; user-facing log is post-mutation, diagnostics remains raw. Limits remain a follow-up. |
| B-064 | Scripting: observability | deferred | P2 | v1 scripting | Per-script timing, trigger match counters, and REPL/eval command. Deferred out of v1; stack traces with source locations and non-fatal script errors remain in v1. |
| B-065 | Scripting: load/reload/unload lifecycle | done | P2 | v1 scripting | Script records keyed by canonical path and generation; `/reload`, `/unload`, and `/scripts`; failed reload leaves the old script active. See [session and script lifecycle](session-lifecycle.md). |
| B-066 | Scripting: unload/reload deleted scripts | queued | P2 | v1 scripting | Resolve loaded scripts by their stored canonical path without requiring the file to still exist, so `/unload` works after deletion or move. Reload still requires readable source. |
| B-067 | Scripting: GMCP support ownership | queued | P2 | v1 scripting | Track GMCP modules registered by each script generation and emit `Core.Supports.Remove` on unload or successful reload. |
| B-068 | Scripting: `on_unload` hook | queued | P2 | v1 scripting | Optional per-script cleanup callback before registrations are removed. Define error handling and whether it runs on reload. |
| B-069 | Shell: variables and bindings | done | P2 | B-065 | Core complete: Lua globals read on demand, runtime `/config <path>` document, `${name}` expansion, tick refresh, MUME GMCP provider, and typed dock formatting removed. Shell surfaces are config templates only; no `shell.set`/ownership map by design. Profile auto-load remains B-072. See [shell variables](shell-variables.md). |
| B-070 | Shell: tick cadence and deadline scheduler | deferred | P2 | B-069 | Revisit the fixed 25 ms shell tick only if measurements justify it. Future option: next-deadline scheduling for script timers, busy frames, GMCP keepalive, and variable polling. See [shell tick](shell-tick.md). |
| B-072 | Shell: config-driven script loading | done | P2 | B-069 | Config `scripts = [...]` loads provider scripts on startup and reloads them on `/config`, resolved relative to the config file. Failed loads/reloads become shell notices; a failed reload keeps the old script. Profile/config selection still uses `--config` or `/config`. |
| B-073 | GMCP: remove typed MUME state | done | P0 | B-069 | Removed typed MUME GMCP state, parsers, accessors, and shell actions. The engine keeps raw GMCP framing, Core handshake/keepalive/Goodbye, MSSP, and MSDP; Lua owns gameplay semantics. |
| B-074 | GMCP: configurable initial packages | done | P0 | B-073 | `[gmcp] packages` controls the initial `Core.Supports.Set`; the generic default is `Core`, `Char`, `Room`. `mume_dev/mume.toml` lists MUME extensions. |
| B-075 | Shell: config schema | done | P1 | B-069 | `[shell]`, `[shell.dock]`, and `[shell.keys]` configure appearance, content rows, input leaders, dock order, and key bindings. `[shell.bindings]` is limited to non-dock surfaces such as the title. In-app help and completion names are centralized in `src/help.rs`, not config. |
| B-076 | Shell: terminal notifications | done | P2 | B-065 | macOS v1 implemented: runtime-only Luau `notify` action, DECSET 1004 focus tracking, OSC 9 fallback, Kitty OSC 99, Ghostty OSC 777, and `[shell.notifications] when = "background" / "always" / "never"` defaulting to background. Linux and Windows Terminal are tracked but not v1-critical. See [terminal notifications](terminal-notifications.md). |
| B-077 | Shell: Linux D-Bus notification fallback | queued | P2 | B-076 | Fast follow after B-076. Linux is capability-based: VTE-family terminals, Alacritty, and xterm have no OSC toast path; add `org.freedesktop.Notifications` when a session bus is available. Keep shell-side focus gating and the same `notify` script API. See [terminal notifications](terminal-notifications.md). |
| B-078 | Shell: player-facing notice/warning channel | queued | P2 | — | Add a first-class `ShellAction::Notice { level, text }` with severity, a bounded notice queue, and a runtime app-supervisor → shell path. Render transient dock notices and/or styled transcript lines. Replace the ad-hoc mix of `ShellAction::Print`, `StatusEvent::Text`/`${app_status}`, startup-only `enqueue_notice`, and log-only `tracing` warnings for nonfatal player-facing issues. Keep fatal shell/render errors on the terminal-restore + stderr path. |
| B-079 | Shell: notification protocol override and detection | queued | P2 | B-076 | Add `[shell.notifications] protocol = "auto" | "osc9" | "osc777" | "osc99"` for env misdetection under SSH/tmux. Decide whether `auto` keeps env heuristics or adds active OSC 99 support querying (`OSC 99 ; i=...:p=?` followed by DA1). Consider Kitty `o=unfocused` terminal-side gating for `background` only; `always` must remain unaffected. |
| B-080 | Shell: notification rate limiting | queued | P2 | B-076 | Add per-script or global notification rate limiting/deduplication so a noisy script cannot spam desktop toasts. Preserve one-shot `notify` semantics and silent policy skips. |
| B-081 | Scripting: reconcile MUD-specific Luau fixtures in Rust tests | queued | P2 | — | Rust tests in `halbarad-script` load `mume_dev/scripts/*.luau` (`target`, `room_chars`, `shell_vars`, `combat`, `herbs`, `xp_per_kill`) and assert MUME-specific behavior; `src/config.rs` also asserts the MUME profile script list. Decide whether these are generic scripting-API contract tests, product-content smoke tests, or should move to a dedicated integration/fixture suite. Define fixture ownership, update policy, and how much of `mume_dev` is test data versus shipped sample content. Prefer generic host/engine fixtures for API behavior and isolate MUD-specific assertions so script changes do not silently couple crate unit tests to game content. |
| B-082 | Scripting: inspect and clear Lua globals | queued | P2 | — | `/unload` intentionally leaves Lua globals behind, so durable script state can outlive its registrations. Add commands to inspect globals and clear a named global or the whole global namespace. Define output limits, value formatting, secret handling, confirmation for bulk clear, and whether clearing is script-scoped or VM-wide. Useful for debugging `mume_xp_per_kill`-style state and cleaning up after experiments. |
| B-083 | Shell: decouple `halbarad-shell` from `halbarad-engine` | queued | P2 | — | Shell-variable polling inverted (app queries `engine.shell_vars` and pushes snapshots into the shell); remaining dependency is presentation actions (`ShellAction`/`StatusEvent`). Revisit after the next batch of work. |
| B-084 | Shell: resolve `StatusEvent` ownership and rows | queued | P2 | B-078, B-083 | After the notice channel in B-078 resolves nonfatal messages, decide the canonical home and translation boundary for the remaining `StatusEvent` protocol/transport rows. `StatusEvent` currently stays engine-owned in `crates/halbarad-engine/src/actions.rs`; `PromptEcho` was removed in `3be704c`, and `Text` is expected to move to the B-078 notice channel. Do not solve by introducing a shared presentation crate or duplicating the enum between engine and shell. |
| B-006 | MXP/MSP/ZMP/LINEMODE layers | deferred | P2 | B-005 | Extension-specific parsing/rendering; keep raw pass-through until then. |
| B-022 | RFC 2066 CHARSET negotiation | done | P1 | B-001 | UTF-8 preferred; ISO-8859-1/US-ASCII fallback; CHARSET request/accept/reject and connection-boundary conversion. |
| B-023 | Grapheme-aware display and editing | done | P1 | — | Grapheme clusters drive text width, wrapping, cursor movement, selection, masking, and prompt cells; width uses whole-cluster measurement. Emoji clusters, ZWJ sequences, variation selectors, skin tones, and flags covered by unit and PTY tests. |
| B-024 | Renderer dock/view abstraction | done | P2 | — | `halbarad_renderer::DockContent` / `render_dock` own stream, help, content rows, composer, wrapping, row reservation, and cursor placement; `DockLayout` holds four `ContentRow`s with `fill`, `base_style`, `left`, `center`, `right`, and `hide_if_empty`; `DockOrder` controls the ordered Content1/Input/Content2/Content3/Content4 slots. |
| B-025 | Extract `halbarad-shell` crate | done | P2 | B-024 | `TerminalShell`, shell state, prompt tracking, input loop, and terminal wiring now live in `crates/halbarad-shell`; app injects `ShellConfig` for dock rows, input leaders, banner, and help templates. |
| B-007 | Real MUD engine and action policy | queued | P0 | — | Stateful `SessionEngine` owns readiness, ECHO/SGA, password prompts, GMCP/MSDP/MSSP, and local input/submit policy; room/chat/game semantics remain. |
| B-008 | Multiline composer and selection | done | P2 | — | Line-based editing, newline paste, shift-arrow selection, selection-aware editing and rendering. |
| B-009 | OSC 8 hyperlinks | done | P2 | — | Links pass through wrapping and history; Markdown styling split to B-020. |
| B-020 | Markdown styling | deferred | P2 | B-009 | Tracked; semantic spans and markdown rendering are not implemented. |
| B-010 | Production tabbed/HUD help and overlays | deferred | P2 | B-003 | Generic scrolling help exists; large views need alternate-screen overlays. |
| B-011 | AI transport and stream integration | deferred | P2 | B-007 | `StreamBuffer` exists; no model transport yet. |
| B-012 | Terminal compatibility matrix | done | P1 | B-002 | Matrix/runbook in `runbook/compatibility-matrix.md`; 2026-12-13 native pass: termlens, tmux 3.8a, kitty 0.51.1, iTerm2 3.7.9, Terminal.app 2.14, and Ghostty 1.4.0 pass. Alacritty, termless, GNU screen, and ConPTY remain unverified/unavailable; WezTerm out of scope. |

## Merge readiness: feat/scripting-v1

Stable IDs for the branch review. Do not renumber.

| ID | Severity | Status | Issue |
|---|---|---|---|
| MR-01 | P1 | done | Preserve `gmcp.register` / `gmcp.unregister` across `GmcpReady`; reserved module names are rejected. `crates/halbarad-script/src/host.rs`. |
| MR-02 | P1 | done | GMCP registration is ready-gated: call `gmcp.register` inside `gmcp.on_ready`; pre-ready calls error; `on_ready` runs immediately when already ready. No replay queue. |
| MR-03 | P1 | done | Same-endpoint reconnect keeps the engine and scripts; a different endpoint gets a new empty VM. `/connect` never loads scripts; `/config` owns script loading. See [session lifecycle](session-lifecycle.md). |
| MR-04 | P1 | done | Engine tick clock is monotonic across shell recreation; script timers and GMCP keepalive survive `/config` and `/connect`. |
| MR-05 | P2 | done | Config-script load-time `send()` is ignored with a visible notice; `/load` runtime `send` still forwards. `src/app.rs`. |
| MR-06 | P2 | done | Preserve the visible screen across `/config` and `/connect` shell recreation. `PinnedRenderer::new_preserving_screen`; existing visible rows are treated as history. |
| MR-07 | P2 | done | Reject multi-cell/wide `fill` values in config and fall back to a space in the renderer for programmatic rows. |
| MR-08 | P3 | done | Reject malformed `[shell]`, `[shell.bindings]`, and `[shell.keys]` types instead of silently falling back to defaults. |
| MR-09 | P3 | done | Clippy is clean with `-D warnings`; plan trailing whitespace removed. |
| MR-10 | P1 | done | Fresh native terminal smoke pass after the dock/config rewrite: Kitty, iTerm2, Terminal.app, tmux, and ConPTY where available. 2026-12-13 pass; ConPTY unavailable (no Windows host). See `runbook/compatibility-matrix.md`. |

MR-10 completed 2026-12-13. The remaining MR items are follow-ups.

## Near-term order

1. B-077 Linux D-Bus notification fallback.
2. B-048 app storage inventory and platform paths.
3. B-039 reverse history search.
4. B-006 extension layers when needed.
5. B-010/B-011/B-020 when prioritized; native compatibility runs tracked in
   `runbook/compatibility-matrix.md`.
