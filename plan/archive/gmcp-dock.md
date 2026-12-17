# GMCP Dock Surface

**Status:** archived; historical typed-dock plan. Typed GMCP state was removed
in MUME-GMCP-01 and formatting was removed in B-069.
**Last updated:** 2026-12-12
**Related:** `plan/backlog.md` B-029/B-069/B-073/B-074, `plan/architecture.md`,
`plan/archive/shell-variables.md`
**Direction:** MUD-specific live dock data now comes from Lua-published shell
variables. The engine only frames raw GMCP and owns Core lifecycle, keepalive,
MSSP, and MSDP; gameplay semantics live in Lua. The shell renders bindings only.
See `plan/archive/shell-variables.md`, `mume/scripts/room_chars.luau`, and
`mume/scripts/shell_vars.luau`. The typed
surface details below are kept as the provider's behavioral specification.
**Code:** `crates/halbarad-engine/src/session/gmcp_session.rs`,
`mume/scripts/room_chars.luau`, `mume/scripts/shell_vars.luau`,
`crates/halbarad-shell/src/state/display.rs`,
`crates/halbarad-renderer/src/dock.rs`

## Implemented

| GMCP source | Dock surface | Current behavior |
|---|---|---|
| `Char.Name` | Provider global | Feeds `mume_app_title`; the shell no longer formats it directly |
| `Char.Vitals` | Provider globals | Feeds `mume_app_title` and `mume_char_status`; the shell no longer formats it directly |
| `Group` self conditions | Provider global | `poison`, `snared`, `bashed`, `blind`, `slept`, `wound`, `hungry`, `thirsty`; `waiting` omitted |
| `Room.Info` | Provider state | `num`, `name`, `area`/`zone`, `terrain`/`environment`, `exits`, `coord`, and `details` are decoded and available to Lua |
| `Room.Chars` | Provider global | Feeds `mume_room_chars` with compact markers, folding, and combat ordering; group members are excluded only when their room-char entry has a label, with a same-room name fallback, and fighting targets are resolved to names |
| `Comm.Channel` | Engine/shell seam only | All advertised channels are enabled; `Comm.Channel.Text` is parsed and delivered to the shell, which deliberately discards it for now |
| `WONT GMCP` | All GMCP surfaces | Resets the `GmcpState` aggregate; the provider clears its globals on the next event |
| `/gmcp <module> on\|off` | Dynamic support lifecycle | Sends `Core.Supports.Add`/`Remove`, clears disabled module state, and ignores traffic for disabled modules |
| `Group` members | Not surfaced | Members and their fields are decoded and stored |
| `Char.StatusVars` | Not surfaced | Stored by the engine; no shell action or template yet |

The secondary row remains reserved even when empty. `DockSlot::Status2` controls
where it sits; `DEFAULT_DOCK_ORDER` preserves the established layout.

## GMCP lifecycle

On `IAC WONT GMCP`, the connection emits `ConnectionEvent::GmcpDisabled`. The
engine then:

- Marks GMCP not ready and stops keepalive scheduling.
- Clears character identity, vitals, status vars, room occupants, group state,
  conditions, channel metadata, and channel enablements.
- Emits existing empty snapshots (`CharName`, `Vitals`, `Conditions`,
  `RoomChars`) plus a `gmcp: disabled` status.
- The shell has no disable-specific branch; bindings render empty after the
  provider clears its globals.
- On the next `WILL GMCP` and `Comm.Channel.List`, channels are enabled again.

## Room occupant rules

- Characters without a string `name` are omitted.
- Input order is MUME character id ascending.
- Markers:
  - `H` — hidden, suffix
  - `󰓾` — your targeted opponent (`flags: ["opponent"]`), prefix, no space
  - `󰞇` — fighting anyone, suffix
  - `󰞇YOU` — fighting you, suffix
- Suffix markers share one leading space: `󰓾snake 󰞇YOU`, `Guard H`.
- Exact labels, including markers, fold as `Nx label`.
- Group and `Room.Chars` ids are separate namespaces; exclude group members by matching `Group.label` to `Room.Chars.labels`, not by id. Filter only room chars that have at least one label. For unlabelled group entries, fall back to exact name only when `Group.mapid` equals `Room.Info.id`.
- Groups sort: target → fighting you → enemy type → fighting others → ally type → remaining, then first-seen id.
- Within a category, groups retain first-seen id order.
- The row is right-aligned and clipped to terminal width.
- The provider's `mume_room_chars` string follows these rules; an empty binding hides
  the content but the row reservation remains.

Implemented in commit `01acbd6`; Room.Chars state landed in `b1bd01f` and
Group self conditions in `cda09d9`.

## Observed but unused

These appeared in a real GMCP trace. None are currently rendered.

| Signal | Observed values | Candidate use |
|---|---|---|
| `Char.Vitals.opponent-hits` | `healthy`, `fine`, `hurt`, `wounded`, `bad`, `awful`, `dying` | Target health beside `󰓾`, or color the target marker |
| `Room.Chars.position` | `standing`, `fighting`, `sleeping`, `resting`, `incapacitated`, `dying`, `stunned` | Compact icons, especially sleeping/stunned/incapacitated/dying |
| `Room.Chars.flags` beyond hidden/opponent | `glowing` | Rare sparkle marker |
| `Room.Chars.type` | `npc`, `player` | Distinguish players with a person icon |
| `Room.Chars.weapon` | dirk, shortsword, stiletto, longsword, broadsword, backsword, rapier, dagger | Armed indicator; likely too noisy for `room:` |
| `Room.Chars.fighting` | `"you"`, other character ids/names, `null` | Swords already indicate combat; target name is not shown |
| `Group` members | `hp-string`, `mana-string`, `mp-string`, `position`, `sanctuary`, conditions | Group health/condition HUD |
| `Char.Vitals.carrying` | `heavy`, `uncomfortable` | Weight warning |
| `Char.Vitals.hidden`, `sneak` | `true`, `"S"` | Stealth indicator |
| `Char.Vitals.ride`, `swim`, `climb` | `true`, `"c"` | Movement-mode indicators |
| `Char.Vitals.weather` | `"~"` | Weather icon, likely rain/snow |
| `Char.Vitals.light` | `"!"`, `"*"`, `"o"` | Unclear encoding; investigate before use |
| `Char.StatusVars` | level, race, subrace, subclass, sex, next-level XP/TP | Character or progress line |
| `Room.Chars.desc` | flavor text, including weapon/fight/mount details | Do not parse; structured fields win |

## Deferred candidates

Recorded as good ideas on 2026-12-07; not scheduled.

1. **Target health** from `opponent-hits`; highest combat value.
2. **Group member HUD** for health, mana, movement, position, sanctuary, and
   conditions; separate from `room:`.
3. **Acute occupant states** (sleeping, stunned, incapacitated, dying) as room
   suffix icons.

Later candidates:

4. **Player and glowing markers** in `room:`; low cost and rare.
5. **Self status icons** for carrying, stealth, ride/swim/climb, and weather.
6. **Character/progress line** from `Char.StatusVars` if the dock has room.

## Comm.Channel

**Status:** basic support implemented 2026-12-07; no filtering, colors, or
notifications yet.

Implemented:

- `Registry` advertises `Comm.Channel 1`.
- `Comm.Channel.List` is parsed into typed channels and all advertised channels
  are enabled once with `Comm.Channel.Enable "<name>"`.
- `Comm.Channel.Text` is parsed into
  `{channel, destination?, talker, talker-type?, text}` and delivered as
  `ShellAction::CommText`.
- The shell intentionally discards `CommText`; channel text never mutates the
  transcript yet.
- `talker-type` values `npc`, `ally`, `neutral`, and `enemy` are retained in
  typed state but do not alter rendering yet.

Live list from MUME on 2026-12-07:

| Channel | Command | Caption |
|---|---|---|
| `tales` | `narrate` | Tales |
| `whispers` | `whisper` | Whispers |
| `tells` | `tell` | Tells |
| `prayers` | `pray` | Prayers |
| `songs` | `sing` | Songs |
| `questions` | `ask` | Questions |
| `says` | `say` | Says |
| `socials` | `smile` | Socials |
| `emotes` | `emote` | Emotes |
| `yells` | `yell` | Yells |

The list is authoritative; do not hardcode it in the client.

Open verification:

- Confirm that enabling channels before character login is honored.
- Before adding a chat surface, determine whether MUME also prints enabled
  channel lines to normal output; dedupe or use GMCP only for metadata if so.

GMCP transcript audit:

- No GMCP payload writes to the transcript except `Core.Goodbye`, which prints
  the server's closing reason alongside `ServerClosing` status. This is a
  connection notice, not chat.

Not built yet: channel rendering, per-channel enable/mute config, channel
completion, filtering, colors, unread/tell indicators, and structured chat
history.

## Guardrails


- Keep `room:` compressed; it is an occupant scan line, not a stat block.
- Prefer structured GMCP fields over parsing `desc`.
- Preserve deterministic folding and category ordering.
- Do not add mapping behavior; `Room.Info`/`Room.Known` use is textual only.
- `waiting` stays omitted from self conditions unless its semantics are confirmed.
- Adding fields requires a template/config path rather than hardcoding player
  preferences where practical.

## Verification

`cargo test --workspace` — 202 tests; `cargo fmt --all -- --check`;
`cargo clippy --workspace --all-targets -- -D warnings`; `cargo deny check`.
