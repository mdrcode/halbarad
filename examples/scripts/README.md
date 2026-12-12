# Sample scripts

Load these from the repo root:

```text
/load examples/scripts/hello.luau
/load examples/scripts/companion.luau
/load examples/scripts/loot.luau
/load examples/scripts/vitals.luau
/load examples/scripts/dice.luau
```

Each file is standalone; load any subset. `/load` is load-only: no hot reload,
and loading the same path twice is an error. Paths are relative to the client
process working directory.

| Script | What it does | Try |
| --- | --- | --- |
| `hello.luau` | Greets you, welcomes rooms, gives a random hello. | `hi` |
| `companion.luau` | Mochi the pocket critter reacts to loot and gets hungry. | `pet`, `feed` |
| `loot.luau` | Keeps a small ledger of things you pick up. | `lootlog` |
| `vitals.luau` | Draws a heart bar from GMCP `Char.Vitals`. | Needs a GMCP server |
| `dice.luau` | Rolls dice locally. | `roll`, `roll 2d6` |

Notes:

- `echo` is display-only and does not feed triggers.
- These aliases do not send anything to the server unless a script calls `send`.
- `companion.luau` and `loot.luau` both watch the same loot lines; load one if
  you want a quieter transcript.
- `vitals.luau` sends `Core.Supports.Add Char.Vitals` when loaded.
