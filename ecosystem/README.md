# Ecosystem research notebooks

One file per MUD client we investigate. These are working notebooks, not essays:
capture findings as they happen, keep source links close to the notes, and let
later entries correct or extend earlier ones.

## Front matter

Every client file starts with the same basic fields:

- `name` — display name
- `website` — most canonical project page (may be the source repository)
- `source` — canonical source repository
- `license` — license as stated by the project
- `platforms` — supported platforms, highlighting notable caveats
- `implementation` — primary implementation language and framework
- `scripting` — automation/scripting language or extension model
- `interface` — `terminal` or `graphical`

Keep front matter limited to stable baseline facts. Put discoveries, edge cases,
version-specific behavior, and open questions in the research log.

## Notebook style

- Append dated entries under `## Research log`: `### YYYY-MM-DD — topic`.
- Record observations, snippets, links, hypotheses, dead ends, and follow-ups;
  no need to turn them into polished prose.
- Do not rewrite old entries into a single narrative. Add a newer dated entry to
  correct or refine an earlier note.
- Prefer source links next to the claim they support.
- Add a new client by copying the front matter shape into a lower-kebab-case file
  and adding it to the index below.

## Clients

| Client | File | Interface | Implementation | Scripting | Canonical page |
|---|---|---|---|---|---|
| Mudlet | [mudlet.md](mudlet.md) | graphical | C++ / Qt | Lua 5.1 | [mudlet.org](https://www.mudlet.org/) |
| TinTin++ | [tintin-plus-plus.md](tintin-plus-plus.md) | terminal | C | TINTIN command language | [tintin.mudhalla.net](https://tintin.mudhalla.net/) |
| BlightMud | [blightmud.md](blightmud.md) | terminal | Rust | Lua 5.4 | [GitHub](https://github.com/Blightmud/Blightmud) |
| Powwow | [powwow.md](powwow.md) | terminal | C | Powwow command language | [hoopajoo.net](https://www.hoopajoo.net/projects/powwow.html) |
