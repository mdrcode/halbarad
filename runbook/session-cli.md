# Session CLI

`halbarad session` inspects stored diagnostics sessions without connecting to a
MUD. It opens the SQLite database read-only: no migrations, writer, retention, or
pruning run.

```sh
halbarad session [--db <path|url>] <command> [options]
```

Database resolution:

1. `--db <path|url>`
2. `HALBARAD_DB`
3. `HALBARAD_STATE_DIR`
4. Platform state directory, falling back to the data directory (`halbarad.db`)

The command works with a database created by a normal `halbarad` run.

## List sessions

```sh
halbarad session list
halbarad session list --limit 50
halbarad session list --json
```

The table shows session UUID, endpoint, UTC start time, event count, and end
reason. `--json` emits a JSON array with `uuid`, `endpoint`, `started_at`,
`ended_at`, `end_reason`, and `event_count`.

## Replay logical events

`replay` reads stored protocol events. It does **not** run the engine.

```sh
halbarad session replay --latest
halbarad session replay <session-uuid>
halbarad session replay --latest --format transcript
halbarad session replay --latest --format events
halbarad session replay --latest --format json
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
halbarad session replay --latest --format events --client
halbarad session replay --latest --format json --payload
halbarad session replay --latest --ansi
halbarad session replay --latest --timing --speed 2
```

The transcript is reconstructed from recorded application bytes, not from a
stored screen. It does not reproduce the original terminal state.

## Simulate engine state

`simulate` runs the **current** `SessionEngine` over recorded server events. It
does not simulate user input, local commands, aliases, macros, triggers, ticks,
or secret input.

```sh
halbarad session simulate --latest
halbarad session simulate <session-uuid>
halbarad session simulate --latest --format state
halbarad session simulate --latest --format actions
halbarad session simulate --latest --format json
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
halbarad session list --limit 20
```

Inspect the newest session as text:

```sh
halbarad session replay --latest
```

Inspect exact event order:

```sh
halbarad session replay --latest --format events
```

Pipe machine-readable events:

```sh
halbarad session replay --latest --format json | jq .
```

Check current engine state transitions:

```sh
halbarad session simulate --latest --format state
```

Inspect engine actions:

```sh
halbarad session simulate --latest --format actions
```

Use an alternate database:

```sh
halbarad session --db /tmp/halbarad.db list
halbarad session replay --db /tmp/halbarad.db --latest
```

## Related

- `plan/diagnostics.md` — storage and replay architecture
- `plan/backlog.md` — B-047 headless replay, B-055 recorded TUI playback
