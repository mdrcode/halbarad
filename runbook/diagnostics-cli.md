# Diagnostics CLI

`halbarad diagnostics` inspects stored diagnostics sessions without connecting to a
MUD. It opens the SQLite database read-only: no migrations, writer, retention, or
pruning run.

```sh
halbarad diagnostics [--db <path|url>] <command> [options]
```

Database resolution:

1. `--db <path|url>`
2. `[diagnostics] directory` in `config.toml`
3. Platform diagnostics directory (`halbarad-diagnostics.db`)

 The command works with a database created by a normal `halbarad` run.
`[diagnostics] enabled = false` only disables runtime writes; read-only
commands still use the configured or platform database path.

## List sessions

```sh
halbarad diagnostics list
halbarad diagnostics list --limit 50
halbarad diagnostics list --json
```

The table shows session UUID, endpoint, UTC start time, event count, payload
bytes, and end reason. `--json` emits a JSON array with `uuid`, `endpoint`,
`started_at`, `ended_at`, `end_reason`, `end_detail`, `event_count`, and
`payload_bytes`.

## Show a session

`show` reads stored protocol events. It does **not** run the engine.

```sh
halbarad diagnostics show --latest
halbarad diagnostics show <session-uuid>
halbarad diagnostics show --latest --format transcript
halbarad diagnostics show --latest --format events
halbarad diagnostics show --latest --format json
```

Selection:

- `--latest` chooses the newest session.
- A positional UUID chooses an exact session.
- The two are mutually exclusive.

Formats:

| Format | Output |
|---|---|
| `transcript` | Server lines/prompts reconstructed with `ServerOutputBuffer`, plus client-origin events; default |
| `events` | One human-readable line per logical event |
| `json` | JSONL, one object per event |

Options:

| Option | Meaning |
|---|---|
| `--no-client` | Exclude client-origin events (server-only view) |
| `--payload` | Include payload hex; events/JSON only |

Examples:

```sh
halbarad diagnostics show --latest --format events
halbarad diagnostics show --latest --format json --payload
```

The transcript is reconstructed from recorded application bytes, not from a
stored screen. It does not reproduce the original terminal state. Client-origin
events are included by default; pass `--no-client` for a server-only view.

## Common workflows

Find a session:

```sh
halbarad diagnostics list --limit 20
```

Inspect the newest session as text:

```sh
halbarad diagnostics show --latest
```

Inspect exact event order:

```sh
halbarad diagnostics show --latest --format events
```

Pipe machine-readable events:

```sh
halbarad diagnostics show --latest --format json | jq .
```

Use an alternate database:

```sh
halbarad diagnostics --db /tmp/halbarad-diagnostics.db list
halbarad diagnostics --db /tmp/halbarad-diagnostics.db show --latest
```

## Related

- `plan/diagnostics.md` — storage and journal inspection architecture
- `plan/backlog.md` — B-047 headless logical journal inspection, B-055 recorded
  TUI playback
