# Diagnostics CLI

`halbarad diagnostics` inspects stored diagnostics sessions without connecting to a
MUD. It opens the SQLite database read-only: no migrations, writer, retention, or
pruning run.

```sh
halbarad diagnostics [--db <path|url>] <command> [options]
```

Database resolution:

1. `--db <path|url>`
2. `HALBARAD_DIAGNOSTICS_DIR`
3. Platform diagnostics directory (`halbarad-diagnostics.db`)

The command works with a database created by a normal `halbarad` run.

## List sessions

```sh
halbarad diagnostics list
halbarad diagnostics list --limit 50
halbarad diagnostics list --json
```

The table shows session UUID, endpoint, UTC start time, event count, and end
reason. `--json` emits a JSON array with `uuid`, `endpoint`, `started_at`,
`ended_at`, `end_reason`, and `event_count`.

## Replay logical events

`replay` reads stored protocol events. It does **not** run the engine.

```sh
halbarad diagnostics replay --latest
halbarad diagnostics replay <session-uuid>
halbarad diagnostics replay --latest --format transcript
halbarad diagnostics replay --latest --format events
halbarad diagnostics replay --latest --format json
```

Selection:

- `--latest` chooses the newest session.
- A positional UUID chooses an exact session.
- The two are mutually exclusive.

Formats:

| Format | Output |
|---|---|
| `transcript` | Server lines and prompts reconstructed with `ServerOutputBuffer`; default |
| `events` | One human-readable line per logical event |
| `json` | JSONL, one object per event |

Options:

| Option | Meaning |
|---|---|
| `--client` | Include client-origin events |
| `--ansi` | Emit raw server application bytes; transcript only |
| `--payload` | Include payload hex; events/JSON only |
| `--timing` | Respect recorded event timing |
| `--speed <factor>` | Playback speed multiplier with `--timing` |

Examples:

```sh
halbarad diagnostics replay --latest --format events --client
halbarad diagnostics replay --latest --format json --payload
halbarad diagnostics replay --latest --ansi
halbarad diagnostics replay --latest --timing --speed 2
```

The transcript is reconstructed from recorded application bytes, not from a
stored screen. It does not reproduce the original terminal state.

## Simulate engine state

`simulate` runs the **current** `TelnetEngine` over recorded server events. It
does not simulate user input, local commands, aliases, macros, triggers, ticks,
or secret input.

```sh
halbarad diagnostics simulate --latest
halbarad diagnostics simulate <session-uuid>
halbarad diagnostics simulate --latest --format state
halbarad diagnostics simulate --latest --format actions
halbarad diagnostics simulate --latest --format json
```

Formats:

| Format | Output |
|---|---|
| `state` | State snapshot per event plus final state; default |
| `actions` | `ShellAction`s emitted per event |
| `json` | JSONL with actions and structured state |

State fields include readiness, echo mode, GMCP package, room, vitals, room
characters, group, channels, MSDP, and MSSP presence. Echo modes are shown as:

```text
echo=none
echo=client
echo=masked
echo=character
```

Simulation is a test/debug tool, not historical reconstruction. The state is
derived by the current engine and can diverge from the original session if the
engine, config, local commands, or scripts differ.

## Common workflows

Find a session:

```sh
halbarad diagnostics list --limit 20
```

Inspect the newest session as text:

```sh
halbarad diagnostics replay --latest
```

Inspect exact event order:

```sh
halbarad diagnostics replay --latest --format events
```

Pipe machine-readable events:

```sh
halbarad diagnostics replay --latest --format json | jq .
```

Check current engine state transitions:

```sh
halbarad diagnostics simulate --latest --format state
```

Inspect engine actions:

```sh
halbarad diagnostics simulate --latest --format actions
```

Use an alternate database:

```sh
halbarad diagnostics --db /tmp/halbarad-diagnostics.db list
halbarad diagnostics replay --db /tmp/halbarad-diagnostics.db --latest
```

## Related

- `plan/diagnostics.md` — storage and replay architecture
- `plan/backlog.md` — B-047 headless replay, B-055 recorded TUI playback
