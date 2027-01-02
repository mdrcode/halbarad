# Phial importance evaluation (MUME profile)

This directory holds the MUME-specific rubric for Phial's first job:
**1–4 line priority classification**.

The Rust core (`halbarad-ai`) owns the generic mechanics: `Importance`
values `1..4`, projection, batching, output validation, and `PhialDisposition`.
This directory owns MUME semantics: what the scores mean for MUME output.

The old 1–3/protected eval corpus was removed. A fresh 1–4 quality-eval corpus
must be authored from reviewed, redacted session slices (starting with the
redacted PK/poison slice under `eval/phial/genesis/`). This is an offline
rubric, not an executable `phial.policy` script; the Luau `phial.policy` API is
not implemented yet.

## Current phase: quality evaluation only

For now, Phial disposition is defined solely from `LineKind` and `is_blank()`:

- blank lines, client notices/banners are excluded from Phial input;
- prompt echoes, user input, and script output are context-only;
- non-blank `server_output` lines are model candidates.

No hard allowlist, protection override, or script annotation participates in
model quality evaluation yet. Protection and MUD-specific heuristics are
deferred to the future Luau profile/annotation path (see
`plan/phial-local-inference.md`).

## 1–4 priority taxonomy

Lower number means higher priority.

| Priority | Meaning | Default renderer intent |
|---:|---|---|
| `1` — Important | High-consequence or attention-worthy information the player should notice now. | Preserve and emphasize/highlight. |
| `2` — Normal | New state or useful context that should be shown normally. | Preserve and show normally. |
| `3` — Background | Useful ambient/contextual information that should not compete for attention. | Preserve; optionally de-emphasize/condense. |
| `4` — Ignorable | Repeated, routine, or cosmetic noise with no new actionable state. | Safe to fold in a burst; revealable. |

The score is per logical line, not per emotional reaction to the prose. When a
line is ambiguous between two adjacent classes, prefer the **safer/higher
priority** class (for example, when unsure between `3` and `2`, choose `2`;
between `2` and `1`, choose `1`). Never make a line more ignorable merely
because it is verbose.

## Labeling rubric

- **Important (`1`)**
  - Safety/danger: poison, bleeding, death, serious injury, low health, stun,
    disarm, traps, being spotted/detected, failed actions, connection failures.
  - High-value communication: tells, private/group/quest messages, urgent
    social coordination.
  - Major state changes or immediate danger that require attention.
- **Normal (`2`)**
  - Movement/navigation state, inventory and equipment, doors, position changes.
  - Combat state changes and ordinary damage/recovery.
  - Rewards, skills, spell/action preparation, shops, ordinary social speech.
- **Background (`3`)**
  - Room descriptions, exits, terrain, scenery, ambient weather/wildlife,
    corpse/item poses.
  - Context that is useful when entering or rereading but should not interrupt.
- **Ignorable (`4`)**
  - Routine combat misses/scratch exchanges that do not report a state change.
  - Repeated descriptions or stale duplicates, filler, and cosmetic noise.

### Current edge-case decisions (2027-01-01)

These are provisional labeling rules for the fresh corpus; revisit if the eval
shows they blur classes:

- **Prompt lines (`server_output`):**
  - Shows another entity's health (for example `*a Man*:Fine>`) → **Normal (`2`)**.
  - Shows the player's low-health status (`HP:Wounded` or worse: `Bad`,
    `Awful`, `Dying`) or low-movement status (`Move:Tired`, `Move:Slow`,
    `Move:Weak`) → **Important (`1`)**, consistent with the low-health rule.
  - All other prompts → **Background (`3`)**.
- **Prompt noise:** short server command-error/input-feedback lines with no
  game-state change (for example `Backstab whom?`) → **Background (`3`)**.
- **Enemy death lines** (`A sleuthing orc is dead! R.I.P.`) → **Normal (`2`)**.
- **Tracks and room-presence lines** → **Normal (`2`)** when they change
  tactical state (for example pursuit tracks or a hostile presence in the
  room); otherwise **Background (`3`)**.
- **Command/score echoes** (`[rev q]`, `[score]`) → **Ignorable (`4`)**.

Future Luau/MUD heuristic annotations may deterministically preclassify lines
or provide protection/allowlist overrides outside the model quality scope.

## Future corpus format

A new evaluation corpus should be UTF-8 JSON Lines, one case per line:

```json
{
  "id": "mume-001",
  "kind": "server_output",
  "category": "ambient",
  "label": 3,
  "text": "The water of a small stream flows softly over the rocks here.",
  "note": "ambient room description"
}
```

- `id` — unique stable case ID.
- `kind` — currently `server_output` only; this is a pure model-quality corpus.
- `category` — MUME semantic bucket for slicing metrics.
- `label` — expected priority score `1`, `2`, `3`, or `4`.
- `text` — target line text as committed to the transcript (without ANSI).
- `note` — short human rationale.

Keep this corpus free of private player identifiers, tells, and session data.
Use representative/generic MUME lines; expand it only from reviewed, redacted
samples.

## Evaluation protocol

When a backend is available:

1. Run the classifier with the MUME policy instructions and a bounded rolling
   context window; classify each `server_output` target line.
2. Report:
   - per-class precision/recall and overall accuracy;
   - important (`1`) recall;
   - false-fold rate (true `1`/`2`/`3` predicted `4`);
   - token count for raw-cleaned versus projected prompts;
   - batch latency and unclassified/fail-open count.
3. Compare the generic context projection against raw-cleaned text on this
   corpus and on a larger redacted session sample before adding any MUME
   compaction hook.

The generic projection lives in `crates/halbarad-ai`; the offline
measurement and scoring examples are:

```text
cargo run -q -p halbarad-ai --example project_lines -- target < input.txt
cargo run -q -p halbarad-ai --example project_lines -- context < input.txt
cargo run -q -p halbarad-ai --example score_eval -- \
  <eval-corpus.jsonl> predictions.txt
```

`predictions.txt` contains one line per corpus case in order: `1`, `2`, `3`,
`4`, or `?` for an unclassified/fail-open result. The scorer reports coverage,
accuracy, important recall, false-fold rate, and per-class precision/recall.
