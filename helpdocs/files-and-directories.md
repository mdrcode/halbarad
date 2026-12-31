# Files and directories

Halbarad separates its files into three locations with different purposes:

| Location | Purpose | Safe to delete? |
|---|---|---|
| **Diagnostics** | Disposable diagnostic data: replay journal and session database (`halbarad-diagnostics.db`), and diagnostic logging | Yes |
| **App home** | Durable user state and user-wide configuration: input history, package registry, package checkout/cache storage, and `config.toml` | No; delete only to reset user state and installed packages or remove configuration |
| **Play logs** | Human-readable session logs that players keep to revisit or share | No, unless you want to discard those logs |

Play logs are sometimes simply called **logs** by MUD players. They are separate from Halbarad's diagnostic files: the diagnostics directory contains machine-oriented replay and debugging data, while play logs are plain, readable records for players.

## Default locations

| Location | Linux | macOS | Windows |
|---|---|---|---|
| **Diagnostics** | `$XDG_CACHE_HOME/halbarad`, or `~/.cache/halbarad` if unset | `$XDG_CACHE_HOME/halbarad`, or `~/.cache/halbarad` if unset | `%LOCALAPPDATA%\halbarad\diagnostics` |
| **App home** | `$XDG_DATA_HOME/halbarad`, or `~/.halbarad` if unset | `$XDG_DATA_HOME/halbarad`, or `~/.halbarad` if unset | `%LOCALAPPDATA%\halbarad\data` |
| **Play logs** | Your configured Documents folder plus `/halbarad/logs`, falling back to `~/Documents/halbarad/logs` | `~/Documents/halbarad/logs` | Your Documents folder plus `\halbarad\logs` (normally `%USERPROFILE%\Documents\halbarad\logs`) |

XDG variables are honored on Linux and macOS only when they contain an absolute path. Relative values are ignored.

## What is stored where

### Diagnostics

The diagnostics directory holds disposable operational data:

```text
halbarad-diagnostics.db       # session metadata and logical protocol replay journal
halbarad-diagnostics.log      # diagnostic/tracing log
```

SQLite may also create `halbarad-diagnostics.db-wal` and `halbarad-diagnostics.db-shm` alongside the database.

- The replay journal in `halbarad-diagnostics.db` is used for debugging, session inspection, and replay tooling. Most players never need to interact with it directly.
- `halbarad-diagnostics.log` is diagnostic output, not a MUD session log.
- The entire diagnostics directory is safe to delete while Halbarad is not running. Halbarad recreates what it needs.
- Completed diagnostics sessions are pruned automatically according to the retention settings.

### App home

The app home is the durable location for user-owned application state and configuration. Its layout is:

```text
halbarad.db        # durable user-state database: input history
packages.toml      # installed package registry
packages/git/      # bare Git mirrors for package sources
packages/store/    # materialized package checkouts by commit
config.toml        # user-wide configuration, auto-loaded at startup
```

User-state records are keyed by server endpoint and, when known, character name. That keeps input history separate between characters on the same server.

`config.toml` is optional. Halbarad discovers and loads it automatically at startup; edit it by hand and restart Halbarad to apply changes. See [Configuration](configuration.md).

- Back up this directory to preserve your input history, installed packages, and configuration.
- Do not delete it unless you intend to reset user state and installed packages or remove your configuration.
- `config.toml` is user-owned and may be edited by hand; the user-state database and package storage are managed by Halbarad.

### Play logs

Play logs are the human-readable session logs players save to revisit, search, archive, or share.

- They are written as MUD JSONL: UTF-8 JSON Lines with one `TranscriptLine` object per line, under the flat play logs directory.
- Halbarad writes one file per application run named `halbarad-YYYYMMDD-HHMMSS.mud.jsonl` (UTC); records include the line ID, RFC 3339 timestamp, kind, and exact rendered text including ANSI/OSC sequences.
- Render a log beside its source file with `halbarad render-log txt <path>` or `halbarad render-log html <path>`; the `.mud.jsonl` suffix becomes `.txt` or `.html`. Both strip ANSI/OSC sequences and open the rendered file with the system default application; if the output file already exists, it is opened again without being overwritten. The HTML output uses a Flexoki-inspired light palette and Darcula-inspired dark palette with a dark-default mode toggle. Omit `<path>` to select the most recent `.mud.jsonl` file in the resolved play logs directory.
- `/render-transcript [html|txt]` in the shell renders the retained transcript to a private temporary file and opens it with the system default application. HTML is the default; omitted lines already evicted by transcript retention are not included.
- They are not diagnostics and should not be deleted when clearing the diagnostics directory.
- Play logs may contain private messages, account details, or other sensitive game content. Review them before sharing, and note that a Documents folder may be synchronized to cloud storage.
- Set `[play_logs] enabled = false` to disable play logs.

## Permissions and data sensitivity

Halbarad creates managed storage directories with private permissions (`0700`) and newly created files with private permissions (`0600`) on Unix. Existing directories and files are left untouched. If you point an environment override at an existing location, restore a backup, or manage files with another tool, manage their permissions yourself. On Windows, managed files inherit the user-profile ACLs under `%LOCALAPPDATA%`; user-chosen locations follow the operating system's defaults.

| Store | Contents | Sensitivity | Reset or cleanup |
|---|---|---|---|
| **Diagnostics directory** (`halbarad-diagnostics.db` and `.log`) | Session journal, replay metadata, and diagnostic tracing | May include server output and submitted input; treat as private | Stop Halbarad and delete the directory |
| **App home** (`halbarad.db`, `packages.toml`, `packages/`, `config.toml`) | Durable input history, expanded commands, endpoint/character context, installed package data, and user-owned preferences/configuration | Personal history, package checkouts, and configuration; secret input is never recorded, but treat the directory as private | Remove the directory only to reset user state and installed packages and delete configuration |
| **Play logs directory** | MUD JSONL session records | May contain private messages, account details, or other sensitive content; treat as private | Delete individual log files or the directory |

## Current availability

| Location | Status in this build |
|---|---|
| **Diagnostics** | Active: the session database and diagnostic tracing log are written here |
| **App home** | Active: stores input history (`halbarad.db`), the package registry (`packages.toml`), package Git/store data (`packages/`), and user-wide configuration (`config.toml`, auto-loaded at startup) |
| **Play logs** | Active: writes one MUD JSONL play log per application run under the play logs directory |

## Changing locations

Override a location with user config or an environment variable:

| Location | Override |
|---|---|
| **Diagnostics** | `[diagnostics] directory` in `config.toml` |
| **App home** | `HALBARAD_HOME_DIR` |
| **Play logs** | `[play_logs] directory` in `config.toml` |

Empty values and relative paths are ignored for environment overrides and fall through to the next default. Diagnostics and play logs paths from `config.toml` may be absolute or relative to the config file. Because `config.toml` lives in app home, `HALBARAD_HOME_DIR` and `XDG_DATA_HOME` also relocate the configuration file.

Examples:

```toml
[diagnostics]
directory = "/tmp/halbarad-diagnostics"

[play_logs]
directory = "play-logs"
```

```sh
HALBARAD_HOME_DIR="$HOME/sync/halbarad" halbarad
```

### Precedence

**Diagnostics:**

1. `[diagnostics] directory` in `config.toml`
2. `$XDG_CACHE_HOME/halbarad` on Linux/macOS, when set to an absolute path
3. `~/.cache/halbarad` on Linux/macOS; `%LOCALAPPDATA%\halbarad\diagnostics` on Windows

**App home:**

1. `HALBARAD_HOME_DIR`
2. `$XDG_DATA_HOME/halbarad` on Linux/macOS, when set to an absolute path
3. `~/.halbarad` on Linux/macOS; `%LOCALAPPDATA%\halbarad\data` on Windows

**Play logs:**

1. `[play_logs] directory` in `config.toml`
2. The operating system's Documents folder plus `/halbarad/logs`

### Diagnostics controls

Diagnostics are configured in `config.toml`; no Halbarad-specific diagnostics
environment overrides are read. Tracing-log filtering follows the standard
`RUST_LOG` environment variable (`EnvFilter` syntax; default `halbarad=debug`).

| Setting | Effect |
|---|---|
| `[diagnostics] enabled = false` | Disable diagnostics writes (session journal and tracing log); existing diagnostics remain readable via the diagnostics CLI |
| `[diagnostics] directory` | Override the diagnostics directory for both the database and log |
| `[diagnostics] retention_days` | Override the default session retention age (30 days) |
| `[diagnostics] retention_sessions` | Override the maximum retained completed sessions (512) |

## Backing up and cleaning up

- **Back up:** the app home directory (including `config.toml`) and the play logs directory.
- **Optional to back up:** diagnostics; it is disposable and can be regenerated or discarded.
- **Clear diagnostics:** exit Halbarad and remove the diagnostics directory. This does not affect configuration, persistent user state, or play logs.
- **Reset user state:** remove the app home directory. This discards saved input history and installed packages and deletes `config.toml`.
- **Delete play logs:** remove individual log files or the logs directory. This discards player-readable logs only.

## Inspecting diagnostics sessions

If you need to inspect the replay journal, use the diagnostics commands:

```sh
halbarad diagnostics list
halbarad diagnostics show --latest
```

If you have moved the diagnostics directory, `--db` or `[diagnostics] directory` in `config.toml` points the diagnostics commands at the database.
