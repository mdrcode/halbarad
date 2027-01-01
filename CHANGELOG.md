# Changelog

<!-- Keep unreleased entries at the top. When cutting a release, move them into a new dated section below. -->

## [Unreleased]

### Known Issues

- The user-state database grows indefinitely and has no pruning or retention
  policy yet.

### Added

- Luau `context.annotate` / `context.clear_annotation` publish ambient context
  annotations without changing user-context scope or resetting state; they
  attach to non-blank committed server output and user input lines. MUME
  `room_id.luau` uses this to annotate both with `mume.room_id` from GMCP
  `Room.Info.id`.
- `halbarad render-log <template> [path]` renders a MUD JSONL play log to a
  sibling `.txt` (plain text) or `.html` (self-contained document with
  Flexoki-inspired light and Darcula-inspired dark palettes plus a
  dark-default mode toggle) file;
  both strip ANSI/OSC sequences and open the rendered file with the system
  default application. Existing output files are opened again without being
  overwritten. Omitting `<path>` selects the most recent `.mud.jsonl` file in
  the resolved play logs directory.
- `/render-transcript [html|txt]` renders the retained in-memory transcript to a
  private temporary file and opens it with the system default application; HTML
  is the default. Rendering runs as a background command job so gameplay and
  input stay responsive.
- Play logs write one MUD JSONL file per application run under the resolved
  `[play_logs]` directory. Each line serializes a committed `TranscriptLine`
  (`id`, `ts`, `kind`, `text`, plus `level` for client notices); logging is
  disabled with `[play_logs] enabled = false`, and
  `[play_logs] flush_interval_seconds` (default `5`) controls batched flushing.
- User config supports named MUD presets under `[preset.<name>]` with an
  endpoint and optional ordered package aliases. Running `halbarad <name>`
  selects a matching preset and auto-loads its packages before connecting;
  preset names are matched case-insensitively; non-matching arguments remain
  raw endpoints.
- `/connect [endpoint|preset]` resolves presets and raw endpoints like the
  startup argument and auto-loads preset packages before connecting. Once a
  target is fixed, `/connect <target>` is refused with an error and bare
  `/connect` reconnects to the fixed target.
- Luau GMCP data tables expose `gmcp.null_keys(table)` so scripts can detect
  explicit JSON `null` object fields, which remain `nil`-valued in the table.
- Diagnostics sessions now record `end_detail`, `event_count`, and
  `payload_bytes`; logical protocol events record `gmcp_module` and
  `payload_bytes`.
- Ctrl-R opens readline-style incremental reverse history search over submitted
  input. The match is highlighted, Ctrl-R steps to older matches, Enter accepts
  the match into the composer, and Escape restores the draft.
- Input history now persists per endpoint/character in the user-state
  database, recalls on startup and context switches, and records attributable
  fragment/expansion metadata without storing secret input. Persistence failures
  surface a warning notice and leave the client running.
- Config loads now print `Loaded: <path>` at startup.
- Luau triggers can mutate server output with `out:gag`, `out:replace`,
  `out:append`, `out:style`, and `out:style_match`. Prompt mutations are
  rejected.
- Resize replay keeps a count-bounded in-memory logical transcript and rewraps
  the newest lines when the terminal resizes. `lines_transcript_memory`
  (default 100,000 logical lines) controls retention, individual lines longer
  than 10,000 bytes are truncated, and `lines_replay_resize` (default
  5,000 logical lines) bounds how much is replayed.
- Package management: `/packages` can add HTTPS Git or local packages, list and
  inspect installed entries, check for upstream default-branch commits, update
  and reload loaded package scripts, and load or reload package-owned script
  units. Failed add/update script loads are reported without automatic storage
  rollback.
  Packages use an installation-global `packages.toml`, an immutable commit
  store, write-once entries, fail-fast multi-process locking, manifest schema 1
  with ordered scripts, and system Git from `PATH`.

### Fixed

- Ambient context annotations are no longer attached to visually blank server
  or user lines, avoiding play-log bloat; blank transcript lines and explicit
  line-specific annotations are preserved.
- Shift-Tab now recalls previous history when the composer is empty or already
  navigating history, matching Tab; non-empty completion still cycles backward.
- MUME `combat.luau` no longer prints a duplicate `> bash <args>` line after
  literal `bash` input; alias expansions and automatic target substitutions
  still echo the command sent.
- Server prompts sent as unterminated partial lines without `IAC GA` (including
  MUME login prompts when SGA is negotiated) now settle after a short idle
  timeout, restoring the live prompt and readiness state.
- MUME room-character handling now clears merged fields for explicit JSON
  `null` updates, omits marks for unresolved numeric `fighting` ids, normalizes
  numeric `Group.label` values with `0` as unlabelled, and prunes unlabelled
  non-group room characters on room changes.
- `/reset` no longer replays stale cached `Room.Chars.Set` or `Group.Set` delta
  baselines; `room_chars.luau` seeds only `Room.Info` and stable self identity
  and treats seeded group state as partial until a live `Group.Set`.
- MUME sample scripts now seed fresh VM state from cached GMCP data after
  `/reset`: room info, self identity, XP checkpoints, and combat baseline.
- MUME sample scripts now clear room/character state on `Core.Goodbye` and
  transport disconnect, and re-enable GMCP channels after reconnect.
- Rapid terminal resize bursts preserve input and the final frame; no-resize
  output preserves native scrollback.
- Local-only commands and aliases no longer clear the live server prompt.
  Compound input sends fragments queued before lifecycle commands such as
  `/config` and `/quit` before handing control back to the supervisor.

### Changed

- MUME targeting logic and aliases moved from `target.luau` into `combat.luau`;
  `target.luau` was removed and the package manifest now loads the current
  sample scripts.
- The MUME target script now keeps `base_target` and supports `t<N>` modifier
  switching (`t orc`, `t2` → `2.orc`, `t1` → `orc`); command aliases send the
  bare command when no target is set (`sh` → `shoot`). The `bash` alias (also `1`) appends
  the target only when a target is set and not fighting. Added `vv` (`track`) and
  `zz` (`pursue`) target aliases, `tk <name>` to set and kill a target, `tbs`
  to set and backstab, and target shorthands
  `tor`/`ttr`/`tan`/`tsw`/`tma`/`twg`/`tpl`/`tsn` and `to`/`tt`/`tm`,
  plus numbered `k2`–`k4`, `bs2`–`bs4`, and `x2`–`x4` aliases that preserve the
  target.
- User config TOML settings are top-level values and sections matching their
  runtime owners: `lines_transcript_memory`, `lines_replay_resize`,
  `compound_delimiter`, `banner`, `[completion]`, `[notifications]`,
  `[shell_bindings]`, `[dock]`, and `[keymap]`. Package manifests use the same
  top-level runtime shell settings.
- Removed `gmcp_modules` configuration from user and package TOML; GMCP
  subscriptions come from protocol defaults and script `gmcp.register` /
  `gmcp.unregister` state.
- Diagnostic tracing filtering respects `RUST_LOG` (default `halbarad=debug`);
  the temporary `[diagnostics] log_filter` setting was removed.
- `[diagnostics] enabled = false` now disables runtime writes only; read-only
  `halbarad diagnostics` commands still resolve the configured or platform
  diagnostics database.
- Diagnostics session retention now defaults to 30 days and 512 sessions.
- Completion ghost previews now default to `ghost_nth_word_chars = 0`,
  matching the former MUME profile.
- GMCP package terminology is unified as module across the connection, engine,
  scripting, and diagnostics metadata.
- `Engine` now uses the concrete `EngineEvent`/`EngineAction` vocabulary
  instead of associated types, removing the matching bounds from scripted
  engine wrappers and mocks.
- Application composition and lifecycle moved from `src/app/` into the new
  `halbarad-supervisor` crate; the binary now handles CLI bootstrap and
  diagnostics dispatch.
- Luau local output is now `print(text)` instead of `echo(text)` and does not
  add a newline automatically; scripts must include `\n` where line breaks are
  desired.
- Managed storage directories and newly created user-state, diagnostics, and
  log files use private Unix creation permissions (`0700` directories, `0600`
  files). Existing paths are left untouched. Storage docs now describe
  permissions, sensitivity, and cleanup.
- Diagnostics storage now resolves to a dedicated diagnostics directory,
  with `halbarad-diagnostics.db` and
  `halbarad-diagnostics.log`. Defaults are `$XDG_CACHE_HOME/halbarad` or
  `~/.cache/halbarad` on Unix and `%LOCALAPPDATA%\halbarad\diagnostics` on
  Windows. User-facing storage docs live in `helpdocs/`.
- Bare `/config` reports `Config: <path>` or `no config loaded` without
  reloading. `/config <path>` applies shell configuration and scripts in place;
  while connected it replaces the VM, keeps the live connection, and ignores a
  configured endpoint with a notice.
- Combat-start detection now only sends a notification; it no longer echoes
  `Combat started` into the transcript or scrollback.
- `/connect` is rejected while already connected with
  `already connected to <endpoint>; disconnect first`; when disconnected, bare
  `/connect` reconnects to the fixed target and `/connect <target>` is refused
  once a target is fixed.
- `/connect` and `/disconnect` preserve the VM, scripts, timers, and globals;
  `/reset` clears the VM and `/config <path>` replaces it. A failed
  `/config <path>` endpoint connect retains its prepared engine for a matching
  `/connect`.
- `/scripts reset` and `/scripts rebuild` are replaced by top-level `/reset`;
  `/scripts` is list/load/reload only. Package-managed scripts keep a
  `<alias> (<path>)` identity and must be reloaded with `/packages reload`.

## [0.1.0] - 2026-12-13

First experimental source release.

### Highlights

- Native terminal MUD client with main-screen scrollback, a pinned live dock,
  history, completion, help, and configurable keybindings.
- Telnet transport with GMCP, prompt generations, echo policy, secret input, and
  logical diagnostics journaling.
- Luau scripting v1: triggers, aliases, timers, GMCP callbacks, shell variables,
  and the `/load` / `/reload` / `/unload` lifecycle.
- Config-driven shell profiles: dock rows, scripts, bindings, keys, and
  `/config` reloads.
- Session lifecycle: `/connect` and `/disconnect`; same-endpoint reconnect keeps
  the engine and scripts, while a different endpoint gets a fresh VM.
- Terminal notifications, OSC 8 hyperlinks, and native scrollback preservation
  across shell recreation.
- Terminal compatibility matrix and headless harnesses for tmux, Kitty, iTerm2,
  Terminal.app, and Ghostty.

### Verification

- `cargo test --workspace`: 384 passed, 5 ignored manual tests.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo fmt --all -- --check`: clean.
- Terminal compatibility: termlens, tmux 3.8a, Kitty 0.51.1, iTerm2 3.7.9,
  Terminal.app 2.14, and Ghostty 1.4.0 pass.
- Release performance: keypress-to-render p50 ~181 µs; diagnostics throughput
  ~273k events/s.

### Known limitations

- No Windows/ConPTY validation. Alacritty, termless, and GNU screen remain
  unverified or unavailable.
- Packaging and installers are deferred; this is a source release.
- Debug builds are substantially slower; use release for performance work.
- Debug keypress handling starves under a synthetic 1,000 lines/s server flood;
  release stays sub-millisecond.
- The 5 ignored tests are manual PTY and performance benchmarks.
