# Phial Prompt Hillclimb

**Status:** active experiment log
**Started:** 2027-01-01
**Last updated:** 2027-01-02
**Branch:** `feat/phial-local-inference`
**Model:** Gemma 4 E2B QAT GGUF / llama.cpp (`gemma4-e2b-gguf`)
**Prompt:** `eval/phial/prompts/mume-priority-v1.txt`
**Related:** `plan/phial-local-inference.md`, `mume/phial/README.md`,
`eval/phial/bench_inference.py`

## Goal

Find the best MUME 1–4 priority-classification prompt for the first Phial job
without changing the model or harness pipeline, and quantify the quality/speed
tradeoff.

## Corpus and protocol

- Corpus: `eval/phial/labeling/pk-poison-eval-512-draft.jsonl` — 512 cases,
  128 per label, 296 unique texts. Labels are **rule-assisted drafts**, not
  locked gold.
- Split: deterministic 256/256 dev/holdout, stratified by label (even/odd
  position within each label after sorting by `source_line_id`).
- Generation: temperature `0`, `max_tokens=16`, context up to 512 lines,
  parser accepts only one digit `1`–`4`.
- Iteration metric: accuracy, per-label F1, Important-vs-rest accuracy, and
  confusion matrix on dev; the winning prompt was validated on holdout and all
  512 cases.
- Harness timing uses the committed replay log through
  `eval/phial/bench_inference.py`; quality testing uses the labeled draft with
  its recorded stream context.

## Iterations (dev split, 256 cases)

| Prompt | Dev accuracy | Change / lesson |
|---|---:|---|
| P0 baseline | 44.9% | Original generic 1–4 prompt; command echoes and detections confused |
| P1 ordered | 62.5% | Ordered decision rules; big gain |
| P2 examples | 66.4% | Added worked examples; examples helped |
| P3 nuanced | 60.9% | Explicit rules, but added exceptions diluted the prompt |
| P4 emphasis | 60.9% | Negative "do not" reminders did not recover accuracy |
| P5 structured | 78.5% | Added prompt, track, hostile-presence, and action-state rules |
| P6 hostile | 80.5% | Separated hostile creature/person action from ambient wildlife |
| P7 rewrite | 74.6% | Overloaded rewrite; Important detection recall collapsed |
| P8 reminders | 87.5% | P6 + concise end-of-prompt reminders |
| **P9 calibration** | **96.5%** | P8 + targeted calibration examples; selected prompt |

Biggest useful changes:

- Make command/score echoes syntactically explicit: a line that is only
  `[...]` is Ignorable `4`, except `[cast '...']` which is a spell action `2`.
- Make prompt rules explicit: low own HP/Move and target-health prompts differ;
  plain/truncated prompts are Background `3`; `Backstab whom?` is prompt noise
  `3`; `HP:Hurt` alone is not Important.
- Explicitly separate Important detection/tells/narrates/failed actions from
  Normal combat/arrival/threat speech.
- Explicitly separate hostile presence/tactical tracks/enemy death (`2`) from
  ambient wildlife/room descriptions/corpse poses (`3`).
- Put concise reminders and calibration examples near the end; the larger
  middle rewrite alone was worse.

## P9 final validation

Full 512 draft:

- **Accuracy:** 484/512 = **94.5%**
- **Holdout accuracy:** 237/256 = **92.6%** (dev 247/256 = 96.5%)
- **Important-vs-rest accuracy:** **97.1%**
- **Per-label F1:** `1=0.94`, `2=0.93`, `3=0.93`, `4=0.98`
- **False-fold rate:** 2/384 non-ignorable rows predicted `4` (0.5%)
- **Parsed:** 512/512
- **Quality-run wall time:** 100.9s (old prompt: 85.5s)

Confusion matrix (rows = gold, columns = predicted):

| Gold \ Pred | 1 | 2 | 3 | 4 |
|---|---:|---:|---:|---:|
| 1 | 121 | 3 | 4 | 0 |
| 2 | 5 | 120 | 3 | 0 |
| 3 | 3 | 6 | 117 | 2 |
| 4 | 0 | 2 | 0 | 126 |

Residual errors on the 512 draft:

- `You have found a sleuthing orc!` (3 Important→Normal)
- `Player3 narrates ...` / `Player3 tells you ...` (Important→Background)
- `o= cSW HP:Wounded Move:Weak>` (Important→Background)
- A few `A ...` room-presence/ambient/track edge cases (Normal/Background
  boundary)
- Two command echoes (`[rev q]`, `[uncover ruby]`) predicted Normal instead of
  Ignorable

## Prompt size

`eval/phial/prompts/mume-priority-v1.txt`:

- 5,882 bytes, 915 words, 49 lines
- **1,719 tokens** with the Gemma 4 E2B tokenizer (raw prompt file)
- **1,790 tokens** as the full system message including the harness suffix

This is intentionally rule/example-heavy; accuracy improved dramatically, but
the prompt is large relative to the original generic prompt.

## Latency and throughput

Harness settings: `python3 eval/phial/bench_inference.py --limit 1000
--context-lines 512`, Gemma 4 E2B QAT GGUF / llama.cpp.

| Metric | Old prompt | P9 prompt | Delta |
|---|---:|---:|---:|
| Inference wall | 98.1s | 108.78s | +10.9% |
| Throughput | 10.20 lines/s | 9.19 lines/s | −9.9% |
| Mean latency | 0.098s | 0.109s | +11ms |
| Median latency | 0.090s | 0.096s | +6ms |
| p95 latency | 0.106s | 0.112s | +6ms |
| Cache hit | 98.7% | 98.99% | slightly better |
| Parsed | 1000/1000 | 1000/1000 | same |

Same-case 512 quality run: old 85.5s → P9 100.9s (+18%).

### Repeat variance

Four 1000-line P9 harness runs (one initial + three repeats):

| Metric | Mean | SD | Range | CV |
|---|---:|---:|---:|---:|
| Throughput | 9.251 lines/s | 0.050 | 9.193–9.317 | 0.54% |
| Inference wall | 108.09s | 0.58s | 107.33–108.78s | 0.54% |
| Mean latency | 108.2ms | 0.8ms | 107–109ms | 0.77% |
| Median latency | 95.5ms | 0.5ms | 95–96ms | 0.52% |
| p95 latency | 111.8ms | 0.8ms | 111–113ms | 0.74% |
| First-call latency | 1.10s | 0.01s | 1.085–1.110s | 0.87% |
| Max latency | 2.75s | 0.01s | 2.745–2.773s | 0.42% |
| Cache hit | 98.99% | 0 | identical | — |

Per-run throughput: `9.193`, `9.317`, `9.281`, `9.214` lines/s.
Token counts were identical across runs: 5,078,411 prompt tokens total,
5,026,940 cached, 2,000 completion tokens.

Conclusion: run-to-run variance is only ~0.5% (CV), while the prompt slowdown
is ~9–11% on the stream harness and ~18% on the 512-case quality run. The
slowdown is real and well above noise. The longer cached system prompt adds
attention/context cost even though prefix-cache reuse remains 98.99%. The
quality gain (+48 percentage points accuracy) currently justifies the cost.

## Caveats and next steps

- Labels are provisional drafts; promote the 512 draft to reviewed gold before
  treating 94.5% as a final quality number.
- P9 calibration examples include dev-corpus phrasing; holdout at 92.6% is the
  better generalization estimate. Re-check on fresh/expanded sessions after
  gold promotion.
- Quality testing was an ad hoc script; consider adding a committed reusable
  scorer/runner for the draft so prompt comparisons are one command.
- Prompt length is now ~1.8k system tokens. If latency matters, try a shorter
  P9-derived prompt after gold labels exist; do not shrink before re-measuring
  quality.
- Re-run E4B/E2B/model comparisons with P9 before changing the leader.

## Checkpoint

- `2dc1cd1ab8` — checkpoint: phial v2 quality eval and hillclimbed prompt.
