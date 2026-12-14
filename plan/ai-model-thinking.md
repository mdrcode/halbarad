# AI Model Thinking — Iteration 1

**Status:** proposal / open design; deferred for v0.1.0
**Last updated:** 2026-12-14
**Related:** `plan/archive/architecture-iter1.md` (AQ-1, AQ-2, AQ-5, AQ-10),
`plan/backlog.md` B-011
**Implementation archive:** AI code is preserved on `rapid-exploration`; there
is no AI implementation on the clean `main` branch.

This file holds model-role thinking. It is intentionally **not** another
architecture AQ: the AQ list is for decisions blocking current work, not every
future model idea.

## Proposed roles

The useful abstraction is latency/privacy contracts, not three fixed model
instances:

| Role | Intended job | Tentative latency target | Locality | Context scope | Invocation |
|---|---|---|---|---|---|
| predict | autocomplete, inline suggestion, next-command hint | p95 < 50 ms to suggestion; cancellable | local-only | current input + recent commands/room | every debounce/keystroke |
| fast | room digest, suggested action, cheap annotation | first token < 1 s; complete < 5 s | local by default | room + small screen window | room entry, explicit cheap action |
| big | full-session analysis, planning, deep lore/context work | seconds to ~60 s | remote by default, explicit opt-in | transcript + persistent memory + retrieval | explicit request or deliberate background job |

In the archived v1 implementation on `rapid-exploration`, the `fast` slot mapped
to **fast** and the `deep` slot mapped to **big**. There is no predictor, and no
AI slots exist on `main`.

## Why this framing

- Interaction latency, enrichment latency, and heavyweight analysis are
  different product problems.
- Privacy expectations differ by context scope: keystrokes, room state, full
  session.
- The tiers can evolve independently; a model swap should not require a UI or
  protocol change.

The tier names should describe the job, not a parameter count. A “fast” tier
could be remote and a “big” tier local; the contract is the budget, context, and
privacy expectation.

## Refinements and risks

- **predict may not be an LLM.** A 50 ms budget is brutal for token generation.
  Use a hybrid: prefix trie / command grammar / n-gram plus a tiny local model
  for semantic suggestions. If it misses its deadline, show nothing.
- **Isolation is mandatory.** Predict cannot share a saturated inference runtime
  with fast or big. Give it priority or a dedicated runtime/process. This feeds
  architecture AQ-1 and AQ-2.
- **Big needs retrieval, not just context length.** Long sessions do not fit in
  a context window. Big-tier work needs transcript search, summaries, and
  room/entity retrieval; otherwise it is an expensive chat call.
- **No automatic big calls.** Remote cost, latency, and privacy require explicit
  user intent or a clearly bounded background job.
- **Model lifecycle is part of the feature.** Loading, quantization, residency,
  swapping, memory footprint, startup time, and crash behavior must be designed.
- **Predictions are suggestions only.** Never auto-execute a MUD command.
- **Embeddings are supporting infrastructure, not a fourth generative tier.** An
  embedding/retrieval index for memory may be useful later; SQLite FTS may be
  enough initially.

## Interfaces implied

- `Predictor` is a distinct contract from the chat `Provider`:
  deadline-aware, cancellable, local-only, returns zero or a few suggestions, no
  conversation state.
- `Provider` remains the streaming contract for fast/big.
- Config should eventually expose `[ai.predict]`, `[ai.fast]`, `[ai.big]`, with
  `deep` as a compatibility alias for `big`.
- Suggestions must never be auto-submitted.

## v0.1.0 position

Do not implement any of this yet. There is no AI code or provider seam on `main`;
preserve the future contract without adding speculative tier configuration or
dead code. The predictor needs a latency prototype before it earns architectural
commitment. See backlog B-011.

## Experiments before implementation

1. Measure a tiny local model’s keystroke-to-first-suggestion latency on target
   hardware; compare with a heuristic predictor.
2. Measure contention: predict while fast is streaming, and while SQLite writes
   are active.
3. Decide whether predict needs a dedicated process/runtime.
4. Prototype big-tier retrieval over persisted transcripts before choosing a
   model/context policy.

## Open questions

- Is a generative predictor viable at the target latency, or is hybrid/heuristic
  the default?
- Should predict and fast share a local model runtime when idle, or remain
  isolated permanently?
- What is the minimum useful full-session context: raw transcript, summaries,
  entity graph, or retrieval?
- Which tier owns session summaries, and when are they generated?
- How do users opt into/out of each tier without turning settings into a model
  management console?
- What telemetry is acceptable for measuring prediction quality without logging
  keystrokes?

## Update log

- **2026-12-06** — Model-role thinking moved out of the architecture AQ list.
  Predict/fast/big recorded as latency/privacy contracts; implementation deferred
  for v0.1.0.
