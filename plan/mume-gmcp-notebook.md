# MUME GMCP Notebook

Open research notes on observed MUME GMCP behavior: payload shapes, gaps,
quirks, and client implications.

## Room.Info authoritative room ids

Observed 2026-12-31 in diagnostics session 42:

- `Room.Info` carries a top-level numeric `id` for the current room, and each
  visible exit object carries the destination room's `id`, for example:
  `Room.Info {"area":"Fornost","environment":"city","exits":{"e":{"id":15795058},"n":{"id":7690034}},"id":13131583,"name":"The Crown of Arnor Inn"}`.
- `Room.Info` arrives before the room description text. In session 42, `id`
  13131583 was sent at seq 3736 and the room title at seq 3739.
- MUME's `help gmcp_room` documents `id` as the room number in
  `[1..0x7fffffff]`, omitted if the room has none or the character cannot see
  well enough. Exits that cannot be seen are omitted as well.
- Implementation: `mume/scripts/room_id.luau` publishes the ambient context
  annotation `{ kind = "mume.room_id", value = <id> }` while an id is known;
  it attaches to committed server output and user input lines.

## Room.Chars omits snaring tangle of roots until combat

Observed 2026-12-17 in **Bushy Grove** (`Room.Info` id `1680484`):

- Server sent `Room.Info {"name":"Bushy Grove",...}`.
- Server then sent `Room.Chars.Set []` — an explicitly empty character set.
- The raw room text still contained:
  `A small tangle of roots is here, snaring YOU.`
- Diagnostics: session 23, seq 2459 (`Room.Info`), seq 2460
  (`Room.Chars.Set []`), seq 2465 (room text).

Earlier evidence from **Abandoned Vineyard** (diagnostics session 9):

- While snared on entering the room, `Room.Chars` reported only the butterfly;
  the tangle of roots was absent.
- After `kill plant`, the server sent:
  `Room.Chars.Add {"desc":"A small tangle of roots is here fighting YOU.","fighting":"you","flags":["opponent"],"id":7,"labels":[],"name":"small tangle of roots","position":"fighting","type":"npc"}`
  (seq 6422).
- Subsequent `Room.Chars.Update` messages tracked its position/combat state.

Conclusion so far: MUME does not report the snaring tangle of roots in
`Room.Chars` while it is merely snaring; it appears once combat/engagement
starts. The client cannot display it from GMCP alone. `mume_room_chars` is
empty because the server sent an empty set, not because the Lua provider
filtered it.

### Open questions

- Which other trap/room-effect mobs are omitted from `Room.Chars`?
- What exactly triggers inclusion: entering combat, targeting the mob, being
  attacked, or a position/flag transition?
- Does the mob disappear from `Room.Chars` again when combat ends, or does it
  remain until removed?
- Should we ever synthesize room occupants from text, or treat these as
  GMCP-invisible entities?

## MMapper hidden-door exit suffixes

Observed 2026-12-18 across diagnostics sessions 1-27:

- MMapper appends hidden-door entries to the end of exit text lines using
  ` - <entries>.`
- 500 lines contained dir-prefixed entries (566 entries total) across three
  line forms:
  - 482 `Exits: ... . - ... .` lines
  - 10 `Exits(emulated): ... . - ... .` lines
  - 8 detailed per-direction listing lines, e.g.
    `  West    - The Gentle Hills - s:hillside.`
- Entry directions are always `n`, `e`, `s`, `w`, `u`, or `d`.
- Entry values fall into three observed categories:
  - name only (288): `e:crystallineboulder`
  - flags only, no name (263): `n:(attention)`
  - name plus flags (15): `n:looserock(oneway)`
- 55 unique door names and 8 unique flag tokens were observed:
  `attention`, `damage`, `deathtrap`, `guarded`, `loop`, `oneway`,
  `rattlesnake`, `underwater`. Combined flags observed:
  `(damage,attention)` and `(oneway,attention)`.
- Maximum observed entries per suffix: 4.

Rough grammar:

```text
line        := regular_exits | emulated_exits | detailed_exit
regular     := "Exits: " <base-exits> "." [ " - " <door-suffix> "." ]
emulated    := "Exits(emulated): " <base-exits> "." [ " - " <door-suffix> "." ]
detailed    := <direction-display> " - " <destination> [ " - " <door-suffix> "." ]

door-suffix := entry ( SPACE entry )*
entry       := dir ":" ( name [ "(" flags ")" ] | "(" flags ")" )
dir         := "n" | "e" | "s" | "w" | "u" | "d"
flags       := flag ("," flag)*
```

Observed examples:

```text
Exits: north. - e:crystallineboulder.
Exits: (north). - e:stoneslab u:escape.
Exits: (south), up, down. - n:looserock(oneway).
Exits: =north=, =east=, south, west. - n:(attention) s:(loop) e:(oneway,attention).
Exits(emulated): south, {down}. - d:boulder.
  South   - You can't distinguish a lot of details. - w:tangle.
  West    - The Gentle Hills - s:hillside.
```

Client implications / gotchas:

- Parse the suffix after the final ` - ` and strip the trailing `.`; detailed
  listing lines can have a prompt glued to the front, e.g.
  `!. cSW>  North   - ... - e:crystallineboulder.`
- The suffix direction is independent of the line's own direction: a
  `South - ...` line can end with `- w:tangle.`, and multiple entries can
  follow one ` - `.
- Raw server payload colorizes names and flags separately:
  `n:\x1b[33mlooserock\x1b[0m(\x1b[33moneway\x1b[0m).`
  ANSI must be stripped before parsing. Per-event `protocol_logical.preview`
  can leave split-SGR fragments such as `[33m`, `0m`, or `33m` when an escape
  sequence crosses event chunk boundaries; reconstruct raw `application_data`
  payloads and strip ANSI there for analysis.
- In observed session 27, `Room.Info` preceded the room text carrying the
  MMapper suffix (seq 686 vs 698-699), so GMCP resets the room exit state
  before text suffixes merge hidden entries.
- Implementation: `mume/scripts/exits.luau` parses these suffixes into durable
  `mume_exits_state.hidden`, merges named entries into `door_names()`, and
  clears hidden entries on `Room.Info` or a summary `Exits:` line without a
  suffix. `completion_hints.luau` consumes `door_names()`.

### Open questions

- Is each MMapper suffix a complete snapshot of known hidden doors for the
  room, or only the entries changed on that line? Current implementation treats
  each suffix as the current hidden set and clears on room reset / bare summary
  `Exits:` line.
- Are flag tokens and their ordering stable across MMapper versions?
- Do detailed listing blocks always append hidden entries to the final line?
- Which rooms emit `Exits(emulated):` versus normal `Exits:`?
