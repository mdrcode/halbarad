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

## Context-length sweep (2027-01-02)

Swept context lengths `0, 16, 32, 64, 128, 256, 512, 1024` on the 512 draft
and the harness. Quality used the draft's stream context with P9; latency used
`--limit 512 --context-lines L` (default `--ctx 8192`; `1024` requires
`--ctx 16384` and otherwise fails at ~8.2k prompt tokens). All runs parsed
512/512.

### Quality (512 draft)

| Context L | Accuracy | Important-vs-rest | False-fold | F1 (1/2/3/4) | Quality wall |
|---:|---:|---:|---:|---|---:|
| 0 | 94.3% (483) | 97.5% | 0.26% | .95/.89/.93/1.00 | 36.9s |
| 16 | **94.7%** (485) | 97.9% | 0.26% | .96/.91/.92/1.00 | 62.4s |
| 32 | 94.1% (482) | 98.0% | 0.26% | .96/.91/.90/.99 | 73.6s |
| 64 | 93.8% (480) | **98.4%** | 0.52% | .97/.90/.89/.98 | 75.4s |
| 128 | 94.1% (482) | 97.5% | 0.26% | .95/.91/.91/.99 | 83.9s |
| 256 | 94.5% (484) | 97.5% | 0.52% | .95/.93/.92/.98 | 90.1s |
| 512 | 94.5% (484) | 97.1% | 0.52% | .94/.93/.93/.98 | 103.8s |
| 1024* | 91.2% (467) | 95.3% | 0.52% | .91/.87/.91/.97 | 108.6s |

`*` `ctx=16384`. Quality is essentially flat from 0–512 (max +0.4pp over
zero context at L16), with L64 best for Important-vs-rest; L1024 degrades
accuracy and adds Normal/Important/Background errors.

### Latency/throughput (harness, 512 lines)

| Context L | Lines/s | Inference wall | Mean | Median | p95 | Cache hit | Rollovers |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 0 | **13.382** | 38.26s | 75ms | 73ms | 85ms | 99.05% | 0 |
| 16 | 10.299 | 49.71s | 97ms | 88ms | 133ms | 97.68% | 70 |
| 32 | 10.468 | 48.91s | 96ms | 85ms | 169ms | 97.75% | 36 |
| 64 | 10.040 | 50.99s | 100ms | 86ms | 105ms | 97.78% | 18 |
| 128 | 8.527 | 60.05s | 117ms | 91ms | 113ms | 97.28% | 8 |
| 256 | 9.458 | 54.14s | 106ms | 91ms | 106ms | 98.45% | 3 |
| 512 | 9.738 | 52.58s | 103ms | 94ms | 112ms | 99.02% | 1 |
| 1024* | 9.693 | 52.82s | 103ms | 100ms | 125ms | 99.29% | 0 |

`*` `ctx=16384`.

Main observations:

- **Zero context is the speed point**: 94.3% accuracy at 13.38 lines/s
  (75ms mean), ~2.6× faster than L512. L16 is the accuracy point: 94.7% at
  10.30 lines/s; L0 and L16 are the practical Pareto points on this draft.
- Context provides little quality benefit on this draft; L64 has the best
  Important-vs-rest (98.4%) and label-1 F1 (.97), while L16 has the best
  exact accuracy (94.7%) and perfect label-4 F1 (1.00).
- **Short contexts have high rollover overhead:** L16/L32 have 70/36 rollover
  calls with p95 latency 133/169ms; L128 is worst overall (8.53 lines/s)
  because 8 rollover calls cost ~1.5s each. L512/L1024 amortize rollovers
  better. Rollover spikes dominate tail latency.
- L1024 is slower and less accurate here; do not enlarge context without a
  quality/latency reason and higher `--ctx`.
- Caveat: these are provisional draft labels and sparse draft contexts; a
  larger/gold corpus and interactive ambiguity cases may change the context
  tradeoff. Re-check L0 vs L16/L64 vs L256/512 after gold promotion.

### Working decision (2027-01-02)

Adopt **L32** as the working context for Phial experiments for now. It is not
the provisional-data accuracy winner (L16 is 3 cases ahead; L0 is much faster),
but it is a deliberate engineering baseline:

- keeps a real context window in play so future context-dependent policies
  (fight onset, repeated descriptions, room memory) have something to work on;
- keeps rollover engineering visible and testable: L32 had 36 rollovers in the
  512-line latency sweep (6.23s rollover cost, p95 169ms);
- working baseline metrics: 94.1% accuracy, 98.0% Important-vs-rest, 10.47
  lines/s, mean 96ms, median 85ms, p95 169ms, 512/512 parsed.

L0/L16 remain speed/accuracy comparison points; revisit the decision after
gold labels and paired context-dependent evaluation. Harness default is now
`--context-lines 32`.

### Context-dependence probe (2027-01-02)

The flat 0–512 quality curve raised the question of whether the model uses
context at all. A small counterfactual probe:

- Target: `A dread guardsman strongly smites your body and tickles it.`
- Context A: enemy arrival/wield only (first engagement).
- Context B: same arrival plus earlier hits (ongoing fight).
- P9 predicted **2 / 2**; appending a context rule to P9 still predicted **2 / 2**
  because P9's earlier fixed rule (combat action/hit → Normal 2) dominates.
- A minimal context-only prompt (1 = first hostile action in a new encounter,
  2 = repeated hit in an ongoing fight) predicted **1 / 2** on the same pair.

Conclusion: E2B can condition on context when the prompt defines a
context-dependent rule without a conflicting fixed rule. The current P9 prompt
and draft labels are largely context-independent, so the flat context sweep
measures a rubric that does not ask for temporal nuance, not a model that is
incapable of using context. To test the desired behavior (for example,
first hostile hit Important, subsequent hits Normal/Background), add explicit
context-dependent policy to the rubric and a paired counterfactual eval;
measure both flip sensitivity and accuracy across context lengths.

## Prompt-length sweep (2027-01-02)

Question: if we double/quadruple the prompt to support more worked examples, when
does quality degrade? Method: P9 prompt expanded with additional synthetic,
rule-consistent worked examples (not eval-corpus rows) to approximate raw
prompt token targets 1x, 2x, 3x, 4x, 6x, 8x. Evaluated on all 512 draft cases
with L32 context and `ctx=16384` (1x reproduces L32's 94.1%). All points parsed
512/512.

### Quality

| Scale | Raw tokens | Full system tokens | Accuracy | Important-vs-rest | F1 (1/2/3/4) | Quality wall |
|---:|---:|---:|---:|---:|---|---:|
| 1x | 1,719 | 1,790 | 94.1% (482) | 98.0% | .96/.91/.90/.99 | 69.1s |
| 2x | 3,436 | 3,508 | 92.8% (475) | 97.9% | .96/.88/.88/.98 | 78.3s |
| 3x | 5,153 | 5,225 | 94.3% (483) | 98.2% | .97/.91/.91/.99 | 87.5s |
| 4x | 6,870 | 6,942 | 94.9% (486) | 98.0% | .96/.92/.93/.99 | 94.4s |
| 6x | 10,301 | 10,373 | **95.7%** (490) | **98.4%** | .97/.93/.94/.99 | 108.0s |
| 8x | 13,741 | 13,813 | 95.5% (489) | 98.2% | .97/.92/.94/.99 | 120.1s |

### Latency/throughput (harness, 512 lines, L32, ctx=16384)

| Scale | Lines/s | Inference wall | Mean | Median | p95 | First call | Cache hit | Prompt tokens |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1x | 10.742 | 47.66s | 93ms | 83ms | 164ms | 1.11s | 97.75% | 1,055,247 |
| 2x | 9.804 | 52.23s | 102ms | 89ms | 182ms | 2.12s | 98.69% | 1,934,863 |
| 4x | 8.363 | 61.22s | 120ms | 101ms | 212ms | 4.58s | 99.22% | 3,693,071 |
| 6x | 7.213 | 70.98s | 139ms | 112ms | 242ms | 7.60s | 99.41% | 5,449,743 |
| 8x | 6.136 | 83.44s | 163ms | 128ms | 281ms | 11.21s | 99.50% | 7,211,023 |

Observations:

- **No quality degradation was observed through 8x** (13.7k raw / 13.8k full
  system tokens): quality stayed 92.8–95.7%, with 6x best (95.7%) and 8x at
  95.5%. The 2x dip (92.8%) is small/noisy; there is no monotonic length
  penalty in this range. Prompt length is therefore not the quality bottleneck
  yet; the observed ceiling is the **server context window** (~8x at
  `ctx=16384` with L32).
- **Latency cost is real and roughly linear:** 8x drops throughput from 10.74
  to 6.14 lines/s, raises mean latency 93→163ms and p95 164→281ms, and raises
  cold first-call prefill 1.1→11.2s. Cache hit rises (97.75→99.50%) because
  the larger system prefix stays cached, but attention/context cost remains.
- **Practical guidance:** 4x (~6.9k system tokens) fits `ctx=8192` on average
  with L32 but has little headroom; 6x/8x require `ctx=16384`. Extra examples
  up to 4x look quality-safe; budget latency accordingly and validate any real
  added examples (this sweep used synthetic consistent examples) on gold
  labels. To find an actual quality degradation point, test beyond 8x with a
  larger context budget and genuinely varied examples.

## Caveats and next steps

- Labels are provisional drafts; promote the 512 draft to reviewed gold before
  treating 94.5% as a final quality number.
- P9 calibration examples include dev-corpus phrasing; holdout at 92.6% is the
  better generalization estimate. Re-check on fresh/expanded sessions after
  gold promotion.
- Quality testing was an ad hoc script; consider adding a committed reusable
  scorer/runner for the draft so prompt comparisons are one command.
- Prompt length is now ~1.8k system tokens. Prompt-length sweep found no
  quality degradation through 8x (~13.8k system tokens), but latency rises
  sharply; keep P9 1x as the working prompt and treat extra examples up to 4x
  as quality-safe only with latency/context budgeting. 6x/8x require
  `ctx=16384`.
- Re-run E4B/E2B/model comparisons with P9 before changing the leader.

## Checkpoint

- `2dc1cd1ab8` — checkpoint: phial v2 quality eval and hillclimbed prompt.
