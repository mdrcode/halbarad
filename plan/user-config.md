# User Config

**Status:** implemented (2026-12-29)
**Last updated:** 2026-12-30
**Related:** `plan/user-state.md`, `plan/cli-args.md`, `plan/package-management.md`,
`helpdocs/configuration.md`, `helpdocs/files-and-directories.md`
**Code:** `src/main.rs`, `crates/halbarad-config`,
`crates/halbarad-shell/src/config.rs`,
`crates/halbarad-package/src/manifest.rs`, `crates/halbarad-script`,
`crates/halbarad-supervisor/src/startup.rs`,
`crates/halbarad-supervisor/src/event_loop.rs`,
`crates/halbarad-supervisor/src/supervisor.rs`

## Goal

Halbarad has one user-wide configuration file that is discovered and loaded
automatically at startup. The user does not pass a config path on the command
line. User-wide settings apply across all MUDs.

Per-MUD settings belong to MUD packages, not to the user-wide config. Named MUD
presets in the user config may auto-load installed packages at startup or when
selected by the first `/connect`; there is no implicit installation or fetching.

Typical startup:

```sh
halbarad mume.org:4242
```

The endpoint comes from the command line, or a positional argument matching a
configured `[preset.<name>]` preset selects that preset's endpoint and startup
packages. If no target was supplied at startup, the first `/connect <target>`
performs the same preset-or-endpoint resolution. The user config is discovered
and loaded automatically.

## Implemented behavior

- User config location: `<app_home>/config.toml`, resolved through
  `HalbaradDirectories::home_dir()` / `HalbaradDirectories::config_path()`.
  Deleting app home removes the config file along with managed app state.
- No `--config <path>` CLI option and no `/config` slash command. Config is
  loaded once at startup; edit the file and restart the app.
- Startup behavior:
  - valid config present: `Loaded: <path>` notice
  - config absent: `No config found, using defaults...` notice
  - present but unreadable, malformed, or failing validation: fatal startup
    error naming the config path and error; exits non-zero without starting the
    shell/TUI and does not fall back to defaults
  - unknown sections/keys are ignored.
- User config schema:
  - root `scripts`: ordered user-wide startup Luau scripts, resolved relative to
    the config file
  - `[preset.<name>]`: named MUD startup targets with required `endpoint` and
    optional ordered `packages` aliases; the table key is the preset name
  - top-level `lines_transcript_memory`, `lines_replay_resize`,
    `compound_delimiter`, and `banner`
  - `[completion]`: completion preview policy (`ghost`, `ghost_first_word_chars`,
    `ghost_nth_word_chars`, `carousel`, `carousel_chars`)
  - `[notifications]`: `when = "background" | "always" | "never"`
  - `[shell_bindings]`: shell template bindings (`title`)
  - `[dock]`: dock rows and input leaders
  - `[keymap]`: key bindings
  - `[diagnostics]`: user-wide diagnostics policy (`DiagnosticsConfig`) for
    enablement, directory (relative paths resolve against the config file),
    retention, queue size, startup pruning, and tracing log filtering
  - `[play_logs]`: play logs enablement (`enabled`, default `true`) and
    player-readable play logs directory override (`directory`) via
    `PlayLogsConfig`; relative paths resolve against the config file
  - no root `endpoint`; raw endpoints come from the startup argument or the
    first `/connect`, while a selected preset may supply its endpoint and
    package aliases
  - no config GMCP baseline and no `[gmcp]` section; GMCP modules come from
    script registrations plus protocol defaults
- Config levels:
  - TOML is parsed once by `src/main.rs` into `(UserConfig, RuntimeConfig)`.
    There is no intermediate `AppConfig` type.
  - Top-level TOML keys are `ConfigNode` definitions with explicit per-config
    node lists in `user_nodes.rs` and `runtime_nodes.rs`.
  - `UserConfig` is immutable after startup and owns `scripts`, `presets`,
    `lines_transcript_memory`, `lines_replay_resize`, `notifications`,
    `completion: CompletionConfig`, `diagnostics: DiagnosticsConfig`, and
    `play_logs: PlayLogsConfig`. The
    supervisor borrows it as `&UserConfig` for startup script loading,
    transcript limits, shell replay limits, notification policy, completion
    preview policy, diagnostics policy, and other user-only settings. Packages
    cannot override these fields.
  - `RuntimeConfig` is mutable and directly owns the shell settings
    (`shell_bindings`, `dock`, `compound_delimiter`, `completions`, `banner`, `help`,
    `keymap`). The supervisor borrows it as `&mut RuntimeConfig` and passes it
    directly to the shell trait and package apply path.
  - `SupervisorOptions` carries only bootstrap inputs (`target`,
    `package_home`, and the resolved `user_state` database config); startup
    notices are emitted by the binary loader. The binary and runtime `/connect`
    resolve arguments through `StartupTarget::resolve` to
    `StartupTarget::Endpoint` or `StartupTarget::Preset(MudPreset)`.
  - `Supervisor` retains the resolved target for the invocation. Once a target
    is fixed, `/connect <target>` is refused with an error and bare `/connect`
    reconnects to the fixed target.
  - Successful package load/reload/add/update calls
    `PackageManifest::apply_to_runtime(&mut RuntimeConfig)` in place. There is
    no `PackageSettings` handoff or pending-settings queue.
  - Failed package loads do not apply manifest settings. `/reset` leaves
    `RuntimeConfig` unchanged.
- `/config` removal includes slash-command vocabulary, supervisor
  outcomes/handlers, config reload preparation, builder config loader callback,
  and script-engine prepared-reload hooks.
- Startup package loading: startup loads user-config scripts, then auto-loads
  the selected preset's package aliases in order before connecting. When
  started without a target, `/connect <preset>` performs the same resolution
  and package auto-loading before connecting. Without a preset, no packages
  are auto-loaded; package operations remain explicit via `/packages`. Missing
  preset packages report load errors and later packages/connect still run.
- Package TOML (`halbarad-package.toml`) supports:
  - `scripts`
  - top-level runtime shell settings (`banner`, `compound_delimiter`,
    `[shell_bindings]`, `[dock]`, `[keymap]`) using the same
    `RuntimeConfig` validation; user-only top-level settings
    (`lines_transcript_memory`, `lines_replay_resize`, `[notifications]`,
    `[completion]`) have no runtime target and are ignored
  - no `endpoint`
  - no `gmcp_modules`; GMCP modules come from script `gmcp.register`/`gmcp.unregister`
    state
  - unknown keys/fields are ignored; known invalid runtime shell settings are
    rejected at manifest parse
- Package settings order: user config (or defaults) always loads first. Loaded
  packages merge the shared nodes they specify in load order; last writer wins;
  unspecified nodes and unspecified fields/entries retain their previous values.
  Replacement policy is per node: `banner` and `compound_delimiter` replace the
  whole value; `[dock]`, `[shell_bindings]`, and `[keymap]` merge specified
  fields/entries (for example, package keymap entries prepend without discarding
  user bindings). Package runtime settings parse into typed `RuntimeOverrides`
  with `Option` fields before `RuntimeConfig::merge`, so invalid settings are
  rejected at manifest parse.
- Package reload continues last-writer-wins: the reloaded package reapplies its
  settings as newest writer; no recomputation from earlier history; omitted
  nodes and fields retain current values.
- `/reset` clears the script VM only; it does not revert user config or
  package-provided shell settings.
- `/packages remove <alias>` remains uninstall-only: it removes the registry
  entry, does not mutate a live VM or applied settings, and leaves loaded
  scripts active until `/reset`. Applied package settings remain for the current
  session; restart stops loading the removed package. A future guard to refuse
  removal with a loaded VM is tracked by `B-130`.
- `mume/mume.toml` migrated to `mume/halbarad-package.toml` as a MUD package
  containing `scripts` and top-level runtime shell settings; endpoint dropped.
- Preset resolution and package auto-loading happen once when the target is
  fixed (startup or the first `/connect`); later `/connect` reconnects reuse
  the retained target without reloading packages.
- User-facing docs updated to describe auto-discovery, app-home config, startup
  notices/fatal invalid config, no `/config`, preset auto-loading, and explicit
  package operations.

## Deferred / follow-up

- Revisit strict schema/key validation later (`B-113`): unknown keys and fields
  are currently ignored in user configs, package manifests, and the package
  registry.
- Package removal guard while VM is loaded (`B-130`).
- Future automatic package loading policy, if any.
- Package settings schema evolution if future MUD settings need fields beyond
  `scripts` and the runtime shell settings.
- `plan/package-management.md` and other active design docs still contain
  historical `/config`/startup-autoload descriptions where noted; update as
  their designs are next revised.
