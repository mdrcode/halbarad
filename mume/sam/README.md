# Sam importance evaluation (MUME profile)

This directory holds the MUME-specific seed taxonomy and labeled evaluation
corpus for Sam's first job: 1–3 line importance classification.

The Rust core (`halbarad-sam`) owns the generic mechanics: `sam.importance`
values `1..3`, model projection, batching, validation, and fail-open behavior.
This directory owns MUME semantics: what the scores mean for MUME output,
which lines are protected, and the examples used to evaluate a policy/model.

`importance-eval.jsonl` is an offline seed corpus, not an executable
`sam.policy` script. The Luau `sam.policy` API is not implemented yet. Do not
add a script that calls it until the host API lands.

## 1–3 taxonomy

| Score | Meaning | Default renderer intent |
|---|---|---|
| `1` — Ignorable | Cosmetic ambient text or routine repetition with no new actionable state. Safe to fold in a burst. | Fold by default; revealable. |
| `2` — Relevant | New state or useful context that is not safety-critical. The player may want to notice it, but it should not interrupt. | Show normally. |
| `3` — Critical | Safety-critical, protected, or high-consequence information. Never fold or hide. | Always show; optionally emphasize. |

The score is per logical line, not per emotional reaction to the prose. When a
line is ambiguous between `1` and `2`, choose `2`: folding useful context is
worse than showing an extra line. When a line is ambiguous between `2` and
`3`, choose `3`: failing open is required.

## Hard allowlist / protected categories

The following are always protected regardless of model confidence. The core
must preserve them before/without model classification; the MUME profile must
also label them `3` in evaluation:

- Prompts, prompt echoes, user input, client notices, and client errors.
- Tells, private messages, group messages, quest messages, and social/group
  coordination.
- Safety/failure lines: death, serious injury, poison, bleeding, stun, disarm,
  traps, being spotted/detected, failed actions, and connection failures.
- Any line a MUME script explicitly annotates with a valid `sam.importance=3`.

If the model is unavailable, times out, returns the wrong number of digits,
returns anything other than `1`, `2`, or `3`, or returns low-confidence output,
**fail open**: show the line. Never turn a parse or transport failure into a
fold decision.

## Labeling rubric

Use the smallest category that explains the label:

- **Ignorable (`1`)**
  - Ambient weather, wildlife, and cosmetic room descriptions.
  - Exit lists, terrain descriptions, and repeated scenery/corpse/item-pose
    descriptions that do not change state.
  - Routine combat exchanges (ordinary misses/hits/scratch text) that do not
    report a state transition.
- **Relevant (`2`)**
  - Inventory changes, normal movement/navigation state, doors opening, and
    equipment usage.
  - Threat/combat state changes (arrival, leaving, aiming/nocking, fleeing,
    escape success) and ordinary damage/recovery not covered by the safety
    allowlist.
  - Rewards, skill improvements, spell preparation, social non-protected
    speech, and shop offers.
- **Critical (`3`)**
  - Every protected category above.
  - Low health / being badly wounded, death, detection, and immediate danger
    warnings.
  - Quest completion/acceptance and group/tell communication.

Context can change a decision in a live classifier (for example, a corpse
description during a fight versus in an empty room). This seed corpus labels
each target line in a neutral context; future corpus revisions should add
explicit `context` arrays for context-sensitive cases and keep labels
versioned.

## Corpus format

`importance-eval.jsonl` is UTF-8 JSON Lines, one case per line:

```json
{
  "id": "mume-001",
  "kind": "server_output",
  "category": "ambient",
  "protected": false,
  "label": 1,
  "text": "The water of a small stream flows softly over the rocks here.",
  "note": "ambient room description"
}
```

- `id` — unique stable case ID.
- `kind` — `server_output`, `user_input`, `client_notice`, or
  `server_prompt_echo`; protected non-server kinds are included to test the
  allowlist boundary.
- `category` — MUME semantic bucket for slicing metrics.
- `protected` — whether the hard allowlist applies.
- `label` — expected importance score `1`, `2`, or `3`.
- `text` — target line text as committed to the transcript (without ANSI).
- `note` — short human rationale.

Keep this corpus free of private player identifiers, tells, and session data.
Use representative/generic MUME lines; expand it only from reviewed,
redacted samples.

## Evaluation protocol

When a backend is available:

1. Run the classifier with the MUME policy instructions and a bounded rolling
   context window; classify each `server_output` target line.
2. Verify protected lines are never folded, even if the model emits `1`.
3. Report:
   - per-class precision/recall and overall accuracy;
   - critical (`3`) recall and false-fold rate (true label `2` or `3` predicted
     `1`);
   - token count for raw-cleaned versus projected prompts;
   - batch latency and fail-open count.
4. Compare the generic context projection against raw-cleaned text on this
   corpus and on a larger redacted session sample before adding any MUME
   compaction hook.

The generic projection lives in `crates/halbarad-sam`; the offline
measurement and scoring examples are:

```text
cargo run -q -p halbarad-sam --example project_lines -- target < input.txt
cargo run -q -p halbarad-sam --example project_lines -- context < input.txt
cargo run -q -p halbarad-sam --example score_eval -- \
  mume/sam/importance-eval.jsonl predictions.txt
```

`predictions.txt` contains one line per corpus case in order: `1`, `2`, `3`,
or `?` for a fail-open result. The scorer reports coverage, accuracy, critical
recall, false-fold rate, and per-class precision/recall. Protected non-server
cases that are kept without a model call should be supplied as `3` if checking
the allowlist outcome, or `?` to record them as unclassified.
