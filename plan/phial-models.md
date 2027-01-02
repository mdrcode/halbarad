# Phial Model Catalog

**Status:** semi-retired reference (2027-01-01) — historical model catalog
**Last updated:** 2027-01-01
**Related:** `plan/phial-local-inference.md`, `plan/backlog.md` B-011
**Baseline machine:** Apple M2 MacBook Air, 16 GB unified memory
**Maintenance:** reference only for now; do not add/update models unless the
catalog is explicitly revived. Active inference research, model decisions, and
benchmarks live in `plan/phial-local-inference.md`. Current working leader:
**Gemma 4 E2B QAT GGUF / llama.cpp**. Legacy 1–3/protected quality results were
removed; active v2 quality eval is the 4-level pure `server_output` priority
scheme (`1` important, `2` normal, `3` background, `4` ignorable) in
`plan/phial-local-inference.md`.

This document tracks candidate local models for Phial, ordered by **weightedness**
(ascending quantized weight footprint, the amount of resident weight memory a
model actually consumes). The summary and per-model tables record the project
context token budgets and the resulting KV-cache and total memory estimates.

## Project token budgets

These are the shared context budgets used for comparisons. They are **total
context tokens**; leave response-token room inside the active budget.

| Budget | Tokens | Approx. lines | Basis |
|---|---:|---:|---|
| **P0 — Short / active** | 4,096 | ~330 | Active-room + recent window |
| **P1 — Default** | 16,384 | ~1,250 | Default Phial context ceiling; covers the 1,000-line preset with headroom |
| **P2 — Deep recency** | 65,536 | ~5,000 | 5k lines = 49,160 prompt tokens + instruction/response headroom |
| **P3 — Session ceiling** | 131,072 | ~13,000 | Full example session = 114,524 tokens |

Line estimates use exact Qwen3.5 tokenization of the real 2025-12-31 session
window: 500/1,000/5,000 lines = **6,023/13,128/49,160 prompt tokens**; the
full 12,526-line gameplay session = **114,524 tokens**. Gemma 4 E4B
tokenization is close (6,076/12,670/48,768). Both are 20–35% above the earlier
~4.7k/9.6k/36.1k characters/token estimate. Measure with each model's
tokenizer before fixing a per-model budget.

## Memory-accounting rules

- **GB** = decimal GB (`10^9` bytes), matching Hugging Face artifact sizes and
  vendor tables. **KiB/MiB** are binary.
- **Weight footprint** = downloaded 4-bit weight artifact used as the baseline
  for totals. Unless noted, it is the `mlx-community` 4-bit `safetensors` size
  measured from the Hugging Face API on 2027-01-01. Gemma 4 also lists the
  official QAT Q4_0 GGUF text artifact and the vendor memory table in its notes.
- **KV F16 estimate** for standard full-attention layers:

  ```text
  bytes/token = layers × 2 (K,V) × kv_heads × head_dim × 2 bytes
  ```

  Sliding-window layers are capped at their window size; KV-shared layers add
  no separate cache; recurrent/linear-attention layers carry a small fixed
  state instead of per-token KV.
- **KV Q8 estimate** = half of F16. This is a planning approximation ignoring
  scales/alignment; use engine-specific quantization and measure.
- **Total memory** = weight footprint + KV cache. It **excludes**:
  - Engine/runtime overhead, activations, Metal buffers: budget roughly
    **0.5–1.5 GB** extra.
  - Qwen3.5 Gated DeltaNet recurrent state (small, typically tens of MB; engine
    and context dependent; measure).
  - Optional multimodal projectors (`mmproj` ~0.99 GB for Gemma 4 E2B/E4B),
    MTP draft models, or separate vision/audio paths.
  - macOS, the TUI, and other applications.
- **Comfort target on the 16 GB Air:** weights + KV + runtime ≤ ~6–7 GB leaves
  useful headroom. Treat totals in the 7–9 GB band as tight and expect
  thermal/memory-pressure throttling.

## Weightedness summary

Ordered lightest → heaviest by baseline 4-bit weight footprint. Total columns
are **weights + F16 KV** at each project token budget (decimal GB, excluding
runtime overhead).

| Rank | Model | Weightedness / params | 4-bit weight artifact | P0 4K | P1 16K | P2 65K | P3 131K | Role |
|---:|---|---|---:|---:|---:|---:|---:|---|
| 1 | **Qwen3.5-0.8B** | 0.8B LM; ~0.85B total artifact | 0.625 GB | 0.68 GB | 0.83 GB | 1.43 GB | 2.24 GB | Ultra-light fallback |
| 2 | **Qwen3.5-2B** | 2B LM; ~2.2B total artifact | 1.722 GB | 1.77 GB | 1.92 GB | 2.53 GB | 3.33 GB | Fast / quality challenger |
| 3 | **Qwen3.5-4B** | 4B LM; ~4.5B total artifact | 3.034 GB | 3.17 GB | 3.57 GB | 5.18 GB | 7.33 GB | Alternative / cache-limited |
| 4 | **Gemma 4 E2B** | 2.3B effective / 5.1B total | 3.551 GB | 3.58 GB | 3.66 GB | 3.96 GB | 4.36 GB | **Current working leader (QAT GGUF / llama.cpp)** |
| 5 | **Gemma 4 E4B** | 4.5B effective / 8B total | 5.147 GB | 5.24 GB | 5.44 GB | 6.24 GB | 7.32 GB | Quality alternative |
| 6 | **Qwen3.5-9B** | 9B LM; ~9.4B total artifact | 5.950 GB | 6.08 GB | 6.49 GB | 8.10 GB | 10.25 GB | Optional quality tier (tight) |

Note ordering: Gemma 4 E2B has fewer *effective* parameters than Qwen3.5-4B
but a larger total artifact because of its Per-Layer Embedding (PLE) tables, so
it sits after Qwen3.5-4B by resident weight footprint. Gemma 4 E4B and
Qwen3.5-9B are close in weight footprint; Qwen3.5-9B is slightly heavier but
has the same per-token attention-KV footprint as Qwen3.5-4B.

## Model details

### 1. Qwen3.5-0.8B (ultra-light fallback)

- **Weightedness:** 0.8B language params; ~0.85B total artifact; 4-bit MLX
  artifact **0.625 GB** (625 MB).
- **License / context:** Apache-2.0; 262,144 tokens native; native multimodal
  (vision encoder); 24 layers: 6 × (3 Gated DeltaNet + 1 Gated Attention).
- **Attention/KV shape:** 6 full-attention layers; 2 KV heads; head dim 256;
  K and V separate → **12 KiB/token F16** (~6 KiB/token Q8). GDN recurrent
  state not included in the table.
- **Role/risks:** fastest/lightest tier; only for extreme latency or battery
  constraints. Weakest reasoning quality in the family; still uses the same
  hybrid cache path as the larger Qwen3.5 models.

| Budget | Approx. lines | KV F16 | KV Q8 | Total F16 (weights+KV) | Total Q8 (weights+KV) |
|---|---:|---:|---:|---:|---:|
| P0 4,096 | ~330 | 50.3 MB | 25.2 MB | 0.676 GB | 0.650 GB |
| P1 16,384 | ~1,250 | 201.3 MB | 100.7 MB | 0.827 GB | 0.726 GB |
| P2 65,536 | ~5,000 | 805.3 MB | 402.7 MB | 1.431 GB | 1.028 GB |
| P3 131,072 | ~13,000 | 1,610.6 MB | 805.3 MB | 2.236 GB | 1.431 GB |

### 2. Qwen3.5-2B (fast / quality challenger)

- **Weightedness:** 2B language params; ~2.2B total artifact; measured 4-bit
  MLX artifact **1.722 GB**; measured `Qwen3.5-2B-Q4_K_M.gguf` **1.281 GB**.
- **License / context:** Apache-2.0; 262,144 tokens native; native multimodal;
  24 layers: 6 × (3 GDN + 1 Gated Attention).
- **Attention/KV shape:** 6 full-attention layers; 2 KV heads; head dim 256 →
  **12 KiB/token F16** (~6 KiB/token Q8).
- **Role/risks:** fast / quality challenger: append-only MLX 4-bit measured
  **5.51 lines/s** at 512 lines (450/450 parsed); needs a fresh v2 quality eval
  before promotion over the current leader. Lower capability than 4B; still a
  native multimodal checkpoint, so account for full artifact memory.

| Budget | Approx. lines | KV F16 | KV Q8 | Total F16 (weights+KV) | Total Q8 (weights+KV) |
|---|---:|---:|---:|---:|---:|
| P0 4,096 | ~330 | 50.3 MB | 25.2 MB | 1.773 GB | 1.747 GB |
| P1 16,384 | ~1,250 | 201.3 MB | 100.7 MB | 1.924 GB | 1.823 GB |
| P2 65,536 | ~5,000 | 805.3 MB | 402.7 MB | 2.528 GB | 2.125 GB |
| P3 131,072 | ~13,000 | 1,610.6 MB | 805.3 MB | 3.333 GB | 2.528 GB |

### 3. Qwen3.5-4B (alternative / cache-limited)

- **Weightedness:** 4B language params; ~4.5–4.7B total artifact; measured
  4-bit MLX artifact **3.034 GB** (`model.safetensors` 3,034,300,695 bytes);
  measured `Qwen3.5-4B-Q4_K_M.gguf` **2.741 GB** (2,740,937,888 bytes).
- **License / context:** Apache-2.0; 262,144 tokens native, extensible to
  1,010,000; native multimodal; 32 layers: 8 × (3 GDN + 1 Gated Attention).
- **Attention/KV shape:** **8 full-attention layers**; 4 KV heads; head dim
  256; K and V separate → **32 KiB/token F16** (~16 KiB/token Q8). GDN
  recurrent state adds a small fixed amount (tens of MB-ish; measure per
  engine).
- **Role/risks:** quality-capable alternative, no longer the near-term test
  default. Rolling-context cache reuse is the blocker in tested engines:
  Qwen3.5-4B MLX append-only scored 2.49 lines/s at 512 lines (vs 9.56 for
  Gemma E2B GGUF), and rolling llama.cpp trials showed poor cache reuse.
  Quality must be re-evaluated under v2 before reconsideration. Native
  multimodal checkpoint; text-only serving should avoid loading/serving vision
  where possible.

| Budget | Approx. lines | KV F16 | KV Q8 | Total F16 (weights+KV) | Total Q8 (weights+KV) |
|---|---:|---:|---:|---:|---:|
| P0 4,096 | ~330 | 134.2 MB | 67.1 MB | 3.169 GB | 3.101 GB |
| P1 16,384 | ~1,250 | 536.9 MB | 268.4 MB | 3.571 GB | 3.303 GB |
| P2 65,536 | ~5,000 | 2,147.5 MB | 1,073.7 MB | 5.182 GB | 4.108 GB |
| P3 131,072 | ~13,000 | 4,295.0 MB | 2,147.5 MB | 7.329 GB | 5.182 GB |

### 4. Gemma 4 E2B (current working leader — QAT GGUF / llama.cpp)

- **Weightedness:** 2.3B effective / 5.1B total parameters; 4-bit MLX artifact
  **3.551 GB**; official QAT Q4_0 GGUF text artifact **3.350 GB** (official
  Gemma table lists ~2.9 GB Q4_0 memory including 20% overhead; our totals use
  the measured artifact to stay conservative). Optional `mmproj` is ~0.99 GB
  and not needed for text-only.
- **License / context:** Apache-2.0; 128K tokens; 35 layers: 28 sliding-window
  (512) + 7 full global; 2.3B effective / 5.1B total with PLE embeddings;
  native multimodal (vision + audio).
- **Attention/KV shape:** KV-shared after layer 14 (`num_kv_shared_layers = 20`):
  15 layers own KV — **12 local sliding layers** and **3 global layers**.
  Local layers: 1 KV head × 256 head dim, capped at 512 tokens → 6.29 MB fixed
  F16 for all 12. Global layers: 1 KV head × 512 global
  head dim, K and V separate → **6 KiB/token F16** (~3 KiB/token Q8).
  Total at any budget = global KV + 6.29 MB fixed local cache; KV-shared layers
  add no separate cache.
- **Role/risks:** **current working leader for Phial v1 testing** on
  quality-adjusted speed. Official QAT Q4_0 GGUF on llama.cpp measured 9.56
  lines/s at 512-line rolling context with 98.58% cache reuse. The independent
  append-only MLX 4-bit path also measured 8.58 lines/s at 512 lines (450/450
  parsed), confirming >8 classifications/s across two harness architectures.
  E2B has a smaller KV footprint and the best measured speed; quality ranking
  is pending the fresh v2 corpus; keep E4B available for comparisons.

| Budget | Approx. lines | KV F16 (global + local) | KV Q8 est. | Total F16 (weights+KV) | Total Q8 (weights+KV) |
|---|---:|---:|---:|---:|---:|
| P0 4,096 | ~330 | 25.2 + 6.3 = 31.5 MB | 15.7 MB | 3.582 GB | 3.566 GB |
| P1 16,384 | ~1,250 | 100.7 + 6.3 = 107.0 MB | 53.5 MB | 3.658 GB | 3.604 GB |
| P2 65,536 | ~5,000 | 402.7 + 6.3 = 408.9 MB | 204.5 MB | 3.960 GB | 3.755 GB |
| P3 131,072 | ~13,000 | 805.3 + 6.3 = 811.6 MB | 405.8 MB | 4.362 GB | 3.956 GB |

### 5. Gemma 4 E4B (quality alternative)

- **Weightedness:** 4.5B effective / 8B total parameters; 4-bit MLX artifact
  **5.147 GB**; official QAT Q4_0 GGUF text artifact **5.155 GB** (official
  Gemma table lists ~4.5 GB Q4_0 memory including 20% overhead; totals use the
  measured artifact). Optional `mmproj` is ~0.99 GB and not needed for
  text-only.
- **License / context:** Apache-2.0; 128K tokens; 42 layers: 35 sliding-window
  (512) + 7 full global; 4.5B effective / 8B total with PLE; native multimodal
  (vision + audio); native function calling and system prompts.
- **Attention/KV shape:** KV-shared after layer 23 (`num_kv_shared_layers = 18`):
  24 layers own KV — **20 local sliding layers** and **4 global layers**.
  Local layers: 2 KV heads × 256 head dim, capped at 512 tokens → **20.97 MB
  fixed F16** for all 20. Global layers: 2 KV heads × 512 global head dim, K/V
  separate → **16 KiB/token F16** (~8 KiB/token Q8). KV-shared layers add no
  separate cache.
- **Role/risks:** quality alternative: QAT GGUF on llama.cpp measured 3.73
  lines/s at 512 lines with 98.58% cache reuse. E4B MLX 4-bit append-only was
  slower (3.25 lines/s); prefer E4B GGUF for quality comparisons rather than
  the active test default. Quality ranking is pending the fresh v2 corpus.
  Very compact long-context KV.
- **Measured Ollama caveat (2027-01-01):** the installed `gemma4:e4b` Ollama
  artifact is NVFP4 safetensors + draft metadata and occupies **9.5 GB**, not
  the 4-bit baseline above. On the 16 GB Air at 49,152 context it reported
  9.34–9.62 GB `size_vram`, pushed system swap to ~5.18 GB, and decoded mostly
  at 2–10 tok/s. Prefer the 4-bit MLX/QAT artifact for Phial and verify memory
  before enabling long contexts.

| Budget | Approx. lines | KV F16 (global + local) | KV Q8 est. | Total F16 (weights+KV) | Total Q8 (weights+KV) |
|---|---:|---:|---:|---:|---:|
| P0 4,096 | ~330 | 67.1 + 21.0 = 88.1 MB | 44.0 MB | 5.235 GB | 5.191 GB |
| P1 16,384 | ~1,250 | 268.4 + 21.0 = 289.4 MB | 144.7 MB | 5.436 GB | 5.292 GB |
| P2 65,536 | ~5,000 | 1,073.7 + 21.0 = 1,094.7 MB | 547.4 MB | 6.242 GB | 5.694 GB |
| P3 131,072 | ~13,000 | 2,147.5 + 21.0 = 2,168.5 MB | 1,084.2 MB | 7.315 GB | 6.231 GB |

### 6. Qwen3.5-9B (optional quality tier — tight on 16 GB)

- **Weightedness:** 9B language params; ~9.4B total artifact; 4-bit MLX
  artifact **5.950 GB** (two safetensors shards).
- **License / context:** Apache-2.0; 262,144 tokens native, extensible to
  1,010,000; native multimodal; 32 layers: 8 × (3 GDN + 1 Gated Attention).
- **Attention/KV shape:** same **8 full-attention layers**, 4 KV heads, head
  dim 256 as 4B → **32 KiB/token F16** (~16 KiB/token Q8). Larger GDN
  recurrent state/hidden size than 4B; measure engine overhead.
- **Role/risks:** optional higher-quality responses when the user accepts
  slower decode and less headroom. P1 is tight, P2 + runtime approaches the
  comfort ceiling, and P3 is not recommended on 16 GB.

| Budget | Approx. lines | KV F16 | KV Q8 | Total F16 (weights+KV) | Total Q8 (weights+KV) |
|---|---:|---:|---:|---:|---:|
| P0 4,096 | ~330 | 134.2 MB | 67.1 MB | 6.084 GB | 6.017 GB |
| P1 16,384 | ~1,250 | 536.9 MB | 268.4 MB | 6.487 GB | 6.219 GB |
| P2 65,536 | ~5,000 | 2,147.5 MB | 1,073.7 MB | 8.098 GB | 7.024 GB |
| P3 131,072 | ~13,000 | 4,295.0 MB | 2,147.5 MB | 10.245 GB | 8.098 GB |

## Considered but not recommended as 16 GB defaults

These remain tracked so we do not re-litigate them without new evidence. Ordered
roughly by weight footprint.

| Model | Weightedness / params | 4-bit footprint / vendor memory | Why not a 16 GB Air default |
|---|---|---:|---|
| **Gemma 4 12B Unified** | 11.95B dense; 48 layers; 256K context | Official Q4_0 ~6.7 GB | Adds runtime/KV to >~8 GB; slower on fanless Air; P2+ gets tight |
| **gpt-oss-20b** | 21B total / ~3.6B active MoE | MXFP4 weights ~12 GB | Weights alone consume most of the usable GPU working set on 16 GB |
| **Gemma 4 26B A4B** | 25.2B total / 3.8B active MoE | Official Q4_0 ~14.4 GB | All experts must be resident; does not fit comfortably on 16 GB |
| **Qwen3.5-27B** | 27B dense | 4-bit well above 16 GB budget | Too large/slow for this hardware class |
| **Gemma 4 31B** | 30.7B dense | Official Q4_0 ~17.5 GB | Exceeds 16 GB before KV/runtime |
| **Qwen3.5-35B-A3B** | 35B total MoE | 4-bit above 16 GB budget | All experts resident; not a 16 GB Air default |

## Adding or updating a model

When considering a new model, update this document and keep the ordering:

1. Confirm license, context length, architecture, parameter counts (effective
   vs total), and multimodal encoders from the official model card/config.
2. Record the exact measured artifact path, quantizer, file size, and date.
3. List attention layers, KV heads, head dim, sliding-window size, KV-sharing
   layers, and recurrent/linear-attention state.
4. Compute F16/Q8 KV and total at P0/P1/P2/P3; show the formula or assumption.
5. Note engine support and any cache caveats (hybrid/SWA checkpointing, KV
   sharing, MTP/speculative decoding, multimodal projector needs).
6. Record whether it is a default, fast tier, alternative, or excluded, and
   why.
7. Add a changelog entry below.

## Changelog

- **2027-01-01** — Initial catalog: Qwen3.5-0.8B/2B/4B/9B, Gemma 4 E2B/E4B,
  plus heavier models rejected as 16 GB defaults. Project token budgets and
  per-model KV/total memory tables use measured tokenizer/window sizes.
- **2027-01-01 (semi-retired / v2 direction)** — Catalog is reference-only.
  The old 1–3/protected eval corpus and trial results were removed; active
  quality eval is the 4-level pure `server_output` priority scheme with
  `LineKind`/`is_blank` disposition, and protection/Luau heuristic annotations
  are deferred. Current working leader: **Gemma 4 E2B QAT GGUF / llama.cpp**;
  active benchmarks and cache findings live in `plan/phial-local-inference.md`.
