# MUME GMCP Notebook

Open research notes on observed MUME GMCP behavior: payload shapes, gaps,
quirks, and client implications.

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
