# Files and directories

Halbarad separates its files into three locations with different purposes:

| Location | Purpose | Safe to delete? |
|---|---|---|
| **Diagnostics** | Disposable diagnostic data: replay journal and session database (`halbarad-diagnostics.db`), and diagnostic logging | Yes |
| **App home** | Durable user state: input history, package registry, and package checkout/cache storage | No; delete only to reset user state and installed packages |
| **MUD logs** | Human-readable session logs that players keep to revisit or share | No, unless you want to discard those logs |

MUD logs are sometimes simply called **logs** by MUD players. They are separate from Halbarad's diagnostic files: the diagnostics directory contains machine-oriented replay and debugging data, while MUD logs are plain, readable records for players.

## Default locations

| Location | Linux | macOS | Windows |
|---|---|---|---|
| **Diagnostics** | `$XDG_CACHE_HOME/halbarad`, or `~/.cache/halbarad` if unset | `$XDG_CACHE_HOME/halbarad`, or `~/.cache/halbarad` if unset | `%LOCALAPPDATA%\halbarad\diagnostics` |
| **App home** | `$XDG_DATA_HOME/halbarad`, or `~/.halbarad` if unset | `$XDG_DATA_HOME/halbarad`, or `~/.halbarad` if unset | `%LOCALAPPDATA%\halbarad\data` |
| **MUD logs** | Your configured Documents folder plus `/halbarad/logs`, falling back to `~/Documents/halbarad/logs` | `~/Documents/halbarad/logs` | Your Documents folder plus `\halbarad\logs` (normally `%USERPROFILE%\Documents\halbarad\logs`) |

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

The app home is the durable location for user-owned application state. Its layout is:

```text
halbarad.db        # durable user-state database: input history
packages.toml      # installed package registry
packages/git/      # bare Git mirrors for package sources
packages/store/    # materialized package checkouts by commit
```

User-state records are keyed by server endpoint and, when known, character name. That keeps input history separate between characters on the same server.

You may keep a configuration TOML file anywhere, including in this directory, but Halbarad does not yet auto-discover `config.toml`. Pass it explicitly with `--config <path>` or load it with `/config <path>`; see [Configuration](configuration.md).

- Back up this directory to preserve your input history and installed packages; back up your configuration file wherever you keep it.
- Do not delete it unless you intend to reset user state and installed packages.
- Configuration files are user-owned and may be edited by hand; the user-state database and package storage are managed by Halbarad.

### MUD logs

MUD logs are the human-readable session logs players save to revisit, search, archive, or share.

- They are stored as plain, readable files under the logs directory, typically organized by profile and session.
- They are not diagnostics and should not be deleted when clearing the diagnostics directory.
- MUD logs may contain private messages, account details, or other sensitive game content. Review them before sharing, and note that a Documents folder may be synchronized to cloud storage. Use `HALBARAD_LOGS_DIR` if you want logs kept elsewhere.

## Permissions and data sensitivity

Halbarad creates managed storage directories with private permissions (`0700`) and newly created files with private permissions (`0600`) on Unix. Existing directories and files are left untouched. If you point an environment override at an existing location, restore a backup, or manage files with another tool, manage their permissions yourself. On Windows, managed files inherit the user-profile ACLs under `%LOCALAPPDATA%`; user-chosen locations follow the operating system's defaults.

| Store | Contents | Sensitivity | Reset or cleanup |
|---|---|---|---|
| **Diagnostics directory** (`halbarad-diagnostics.db` and `.log`) | Session journal, replay metadata, and diagnostic tracing | May include server output and submitted input; treat as private | Stop Halbarad and delete the directory |
| **App home** (`halbarad.db`, `packages.toml`, `packages/`) | Durable input history, expanded commands, endpoint/character context, and installed package data | Personal history and package checkouts; secret input is never recorded, but treat the directory as private | Remove the directory only to reset user state and installed packages |
| **Configuration file** (path passed with `--config`/`/config`) | User-owned preferences and script references | User-managed | Edit or remove the file directly |
| **MUD logs directory** (when saving is implemented) | Player-readable session output | May contain private messages, account details, or other sensitive content; treat as private | Delete individual log files or the directory |

## Current availability

| Location | Status in this build |
|---|---|
| **Diagnostics** | Active: the session database and diagnostic tracing log are written here |
| **App home** | Active: stores input history (`halbarad.db`), the package registry (`packages.toml`), and package Git/store data (`packages/`). Configuration is currently loaded from the path passed with `--config` or `/config`; there is no automatic `config.toml` discovery yet |
| **MUD logs** | Path is defined; saving player-readable MUD logs is not yet available |

## Changing locations

Set an environment variable to an absolute path to override a location:

| Location | Environment variable |
|---|---|
| **Diagnostics** | `HALBARAD_DIAGNOSTICS_DIR` |
| **App home** | `HALBARAD_HOME_DIR` |
| **MUD logs** | `HALBARAD_LOGS_DIR` |

Empty values and relative paths are ignored and fall through to the next default. A directory-specific override takes precedence over XDG variables.

Examples:

```sh
HALBARAD_DIAGNOSTICS_DIR=/tmp/halbarad-diagnostics halbarad
HALBARAD_HOME_DIR="$HOME/sync/halbarad" halbarad
HALBARAD_LOGS_DIR="$HOME/local/mud-logs" halbarad
```

### Precedence

**Diagnostics:**

1. `HALBARAD_DIAGNOSTICS_DIR`
2. `$XDG_CACHE_HOME/halbarad` on Linux/macOS, when set to an absolute path
3. `~/.cache/halbarad` on Linux/macOS; `%LOCALAPPDATA%\halbarad\diagnostics` on Windows

**App home:**

1. `HALBARAD_HOME_DIR`
2. `$XDG_DATA_HOME/halbarad` on Linux/macOS, when set to an absolute path
3. `~/.halbarad` on Linux/macOS; `%LOCALAPPDATA%\halbarad\data` on Windows

**MUD logs:**

1. `HALBARAD_LOGS_DIR`
2. The operating system's Documents folder plus `/halbarad/logs`

### Diagnostics controls

| Variable | Effect |
|---|---|
| `HALBARAD_DIAGNOSTICS=0` | Disable diagnostics session journaling (`false`, `off`, and `no` also disable it) |
| `HALBARAD_DIAGNOSTICS_DIR=0` | Disable diagnostics storage, including the diagnostic tracing log (`false`, `off`, and `no` also disable it) |
| `HALBARAD_RETENTION_DAYS` | Override the default session retention age (30 days) |
| `HALBARAD_RETENTION_SESSIONS` | Override the maximum retained completed sessions (512) |
| `RUST_LOG` | Control diagnostic tracing-log filtering |

## Backing up and cleaning up

- **Back up:** the app home directory, your configuration file (wherever you keep it), and the MUD logs directory.
- **Optional to back up:** diagnostics; it is disposable and can be regenerated or discarded.
- **Clear diagnostics:** exit Halbarad and remove the diagnostics directory. This does not affect configuration, persistent user state, or MUD logs.
- **Reset user state:** remove the app home directory. This discards saved input history and installed packages; your configuration file is separate.
- **Delete MUD logs:** remove individual log files or the logs directory. This discards player-readable logs only.

## Inspecting diagnostics sessions

If you need to inspect the replay journal, use the diagnostics commands:

```sh
halbarad diagnostics list
halbarad diagnostics show --latest
```

If you have moved the diagnostics directory, `--db` or `HALBARAD_DIAGNOSTICS_DIR` points the diagnostics commands at the database.
