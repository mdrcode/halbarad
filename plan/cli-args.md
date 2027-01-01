# CLI arguments and help

**Status:** notes; design pending
**Last updated:** 2026-12-31
**Related:** `src/main.rs`, `src/diagnostics/cli.rs`,
`src/diagnostics/run.rs`, `helpdocs/configuration.md`,
`runbook/diagnostics-cli.md`, `runbook/play-log-querying.md`,
`plan/backlog.md`

**User-config update:** `plan/user-config.md` is implemented: config is
auto-discovered at `<app_home>/config.toml`, loaded once at startup, and changed
only by restarting the app; `--config` and `/config` were removed. The
current-behavior section below reflects the current parser; design sections
remain pending.

## Purpose

Capture the CLI/help findings from the help-docs audit so we can design the
argument and help system deliberately later. Nothing here is implemented yet.

## Current behavior

### Top level (`src/main.rs`)

Invocation forms currently recognized:

```text
halbarad [endpoint|preset]
halbarad diagnostics [diagnostics args...]
halbarad render-log <template> [path]
```

- The first argument selects the `diagnostics` or `render-log` subcommand only
  when it exactly matches that name; all remaining arguments are forwarded to
  the selected subcommand.
- The first positional argument becomes the endpoint or preset name. A second
  positional argument errors with `unexpected argument: <arg>`.
- There is no `-h`/`--help` handling, no `--version`, and no `--` option
  terminator.
- `-h` or `--help` falls through as a positional endpoint/preset. The app starts
  the shell, attempts an endpoint connection, and queues a `connect failed:`
  startup notice rather than printing help.
- Unknown flag-like arguments behave the same way if first
  (`halbarad --bogus` becomes an endpoint/preset) or error as a second positional
  argument (`unexpected argument: --bogus`).
- Because `diagnostics` and `render-log` are recognized only as the first
  argument, `halbarad foo diagnostics` treats `diagnostics` as a second
  positional argument and errors instead of selecting the subcommand.

Startup failures intentionally keep the shell running: missing/invalid config
becomes a `config failed:` notice, and endpoint connection failure becomes a
`connect failed:` notice. A usage error from `parse_args` still exits before
the shell starts.

### Diagnostics CLI (`src/diagnostics/run.rs`, `src/diagnostics/cli.rs`)

- `src/diagnostics/run.rs:8-14` scans **all** arguments for `-h` or `--help`
  before parsing; any match prints the global diagnostics help and exits
  successfully (even if other arguments are present).
- Global options: `--db <path|url>`.
- Commands: `list` (`--limit <n>`, `--json`) and `show` (`--latest`,
  `--format transcript|events|json`, `--no-client`, `--payload`, or a session
  UUID).
- Help text is hard-coded in `DiagnosticsCli`'s `print_help()`; parsing errors
  use `anyhow` messages and are returned from `run`.
- There is no per-command help; `diagnostics list --help` and
  `diagnostics show --help` both print the same global diagnostics help.

### Documentation referring to CLI behavior

- `helpdocs/configuration.md` documents config/startup behavior but not the
  top-level usage/help contract.
- `runbook/diagnostics-cli.md` documents diagnostics commands/output but does
  not currently mention `-h`/`--help`.
- Runbooks use `runbook/local_fixture.py` with an explicit endpoint for manual
  fixture checks.

## Problems to solve

1. `halbarad --help` / `-h` looks like it should work but attempts a connection
   to the literal endpoint `--help` and leaves the user in a disconnected shell
   with a startup notice.
2. Unknown options can silently masquerade as an endpoint.
3. There is no single, discoverable top-level usage contract; diagnostics has
   separate help text.
4. `diagnostics` and `render-log` are positionally special and cannot follow
   other arguments or shared options.
5. No `--version` or option terminator, and no subcommand-specific help.
6. `-h`/`--help` anywhere in diagnostics args acts as global help; that
   behavior may or may not be desirable once subcommands have their own help.
7. CLI usage docs are spread across `helpdocs/` and runbooks without a canonical
   usage page.

## Design questions for later

- **Help surface:** separate top-level help, diagnostics help, and per-command
  help? Suggested shape:
  - `halbarad --help` / `-h`: top-level usage, subcommands, global options,
    exit 0, no shell startup.
  - `halbarad diagnostics --help`: diagnostics usage.
  - `halbarad diagnostics list --help` / `show --help`: command-specific options.
- **Parser:** hand-written parser vs a CLI dependency (`clap` or similar).
  Current code is tiny and avoids dependencies; decide whether help/version/
  subcommands justify one.
- **Unknown options:** reject unknown `-*`/`--*` with a clear usage error and
  non-zero exit code. Decide whether `--` ends option parsing for endpoints
  beginning with `-`.
- **Subcommand placement:** should shared options be accepted before a
  subcommand, or must `diagnostics`/`render-log` remain strictly first? If
  accepted globally, decide which options apply to which subcommands.
- **Version output:** add `--version`? What version string (`halbarad 0.1.0`)?
- **Output/errors:** help to stdout; parse errors to stderr with usage;
  confirm exit codes for usage errors vs runtime/startup failures.
- **Interaction with shell failure policy:** usage errors should exit before
  the shell starts; connection/config failures should continue to enter the
  shell with notices as they do now.
- **Docs/source of truth:** keep top-level usage text near the parser or in a
  single shared usage module; update `helpdocs/` and
  `runbook/diagnostics-cli.md`; add a test that help/docs cover the same
  options.

## Proposed acceptance criteria (when revisited)

- `halbarad -h` and `halbarad --help` print top-level usage and exit 0 without
  starting the shell or connecting.
- Unknown options produce a usage error and non-zero exit, not an endpoint
  connection attempt.
- `halbarad --version` behavior is decided and tested (if added).
- `halbarad diagnostics -h/--help` and per-command help work as designed.
- Parser behavior has unit tests in `src/main.rs`/diagnostics CLI tests.
- `helpdocs/configuration.md` (or a new CLI usage page linked from
  `helpdocs/README.md`) and `runbook/diagnostics-cli.md` document the final
  contract.
