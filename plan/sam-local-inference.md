# Sam: Pluggable Local Inference Research

**Status:** research / proposal
**Last updated:** 2027-01-01
**Branch:** `feat/sam-local-inference`
**Related:** `plan/sam-models.md`, `plan/backlog.md` B-011, B-136, `plan/annotations.md`,
`plan/play-logs.md`, `plan/archive/architecture-iter1.md`
**Supersedes:** the deleted `plan/ai-model-thinking.md` (iteration-1 model-role note)

## Direction

Two AI levels for Halbarad:

- **Sam** — local, on-device, always with you. It consumes committed
  `TranscriptLine`s through the transcript/observer model, maintains a
  bounded sliding context window, and keeps a warm prefill cache for many fast,
  small questions. Sam is local-only and never auto-executes MUD commands.
- **Istar** — remote, agentic, high-powered. It cannot carry the whole
  transcript, so it will use explicit tools/MCP to search and query context.

This document is about **Sam** only. Istar remains a separate, explicit,
opt-in boundary.

Non-goals:

- No GPU maxxing and no single-model lock-in.
- No requirement that users own a high-memory or discrete-GPU machine.
- No silent network calls for Sam.
- No raw KV-tensor manipulation in Halbarad unless engine APIs prove
  insufficient. Halbarad owns context planning and cache orchestration; the
  inference engine owns model tensors, attention/recurrent state, tokenization,
  and chat templates.
- No automatic execution of model suggestions.

Everything selected below is open source software with open weights
(Apache-2.0 or MIT).

## Primary use case: AI-powered spam reduction

Sam's first high-value job is not open-ended Q&A: during spammy sessions,
classify each MUD output line (or burst) by importance so the renderer can
collapse/hide noise without losing the logical transcript.

This is a much better fit for lightweight local inference than chat:

- Many tiny decisions, not long generations: one constrained importance digit
  per line on a **1–3 scale** (`1` = ignorable, `2` = relevant, `3` =
  critical), so output cost is 1 token per line rather than a sentence.
- Classification usually needs only local context — current room/combat,
  recent lines, player state — not the full 5,000-line window. A small cached
  rolling context plus a new line is enough; a larger Sam context is for
  richer questions.
- Batches are natural: lines arrive in bursts (the 55-minute sample session
  emitted 10,569 server lines, ~3.2 lines/s average with much higher bursts),
  so one request can classify a chunk and amortize latency.
- Constrained output, no tools, no free-form generation, no prompt-injection
  action surface. Treat MUD text as untrusted data and fail open: if Sam is
  slow, unavailable, or uncertain, show the line.
- The smallest models may be sufficient. Use the fast tier (0.8B/2B) for the
  classifier; 4B decoding is usually too slow for a live pre-commit gate
  unless requests are batched/parallelized.

### MUD-agnostic boundary

Keep the Rust core strictly MUD-agnostic:

- `halbarad-*` owns generic mechanics: transcript observation, context
  assembly, batching/queueing, backend calls, output validation, fail-open,
  generic `sam.importance` (`1..3`) annotations, and renderer threshold
  policy.
- A MUD package/user profile owns MUD semantics: the rubric/prompt wording,
  example lines, hard allow/deny rules (tells, group, quest, safety, combat
  wording, exits, etc.), state/context features, and heuristic candidate
  patterns. These belong in Luau/config package data (for MUME, under `mume/`),
  never as hardcoded MUME strings or regexes in the Rust core.
- Core may generically protect `LineKind` categories that are already
  Halbarad concepts (user input, client notices/errors, prompt echoes), but
  MUD-specific safety rules and importance definitions come from the active
  profile.
- Deterministic prefilters must be profile-driven or script-owned — for
  example generic duplicate/run folding in core, while MUME-specific patterns
  live in the MUME package. Another MUD must be able to supply a different
  profile without recompiling Halbarad.
- Keep MUME fixtures in package/script tests; core tests use synthetic lines
  and generic profiles.

### Proposed Luau API for MUD-specific code

Keep the new API deliberately small; existing script APIs already cover MUD
heuristics and state:

- Existing triggers (`trigger`, `trigger_literal`, `trigger_glob`) express
  MUD-specific patterns.
- Existing line mutation `out:annotate({ kind = "sam.importance", value = 1 | 2 | 3 })`
  lets a MUD script assign deterministic scores, hard allowlist critical lines
  (`3`), or force-fold obvious noise (`1`). Sam skips model classification for
  lines that already have a valid `sam.importance` annotation.
- Existing `gmcp`/`gmcp.receive`, `out:is_prompt()`, and ambient
  `context.annotate` APIs remain the MUD state and metadata sources.

Add one small profile API, with MUD semantics supplied by Luau:

```lua
sam.policy({
    instructions = [=[ ... MUD-specific 1-3 rubric, examples, allowed/denied categories ... ]=],
    context = function()
        return {
            hp = gmcp.Char.Vitals.hp,
            mana = gmcp.Char.Vitals.mana,
            room = gmcp.Room.Info.name,
            room_id = gmcp.Room.Info.id,
        }
    end,
})
```

- `instructions` (required string): trusted profile rubric and few-shot
  guidance for the 1–3 scale. Core wraps it as trusted instructions and treats
  transcript lines as untrusted data.
- `context` (optional function): returns a bounded JSON-serializable table of
  current MUD state to include in the classifier prompt; core owns limits,
  validation, and serialization. Called when a classification batch is built;
  errors or invalid values fail open.
- `sam.policy` is generation-owned like other registrations: reload replaces
  it, failed reload keeps the old policy, `/reset` clears it. Proposed v1 rule:
  one active policy per session; duplicate registration from another script is
  rejected with a clear script error. (Revisit if multiple MUD profiles must
  compose.)
- Batching, timing, timeouts, label parsing, fail-open behavior, the generic
  `sam.importance` annotation, and renderer thresholds stay in the Rust core.
- No async Lua callback API is needed for v1: deterministic scoring uses
  existing trigger annotations, while core batches remaining lines. A future
  `sam.on_score`/result callback can be added only if a MUD script needs to
  react to model scores directly.

Pipeline ordering matters: script triggers must run and attach deterministic
`sam.importance` annotations before the Sam gate inspects/classifies a
`ServerOutput` line.

### Model context projection (alternate rendering)

Treat the model prompt as a **third rendering surface**, separate from terminal
rendering and play-log records:

- `TranscriptLine` stays the canonical logical line. Play logs keep it intact;
  the renderer shows it; Sam gets a **model-only projection** built from it.
  Never mutate the transcript to make a summary; projections can be recomputed,
  versioned, and audited.
- A generic core projection should strip ANSI/OSC, normalize line endings and
  whitespace, preserve line kind and a stable line ID, and optionally project
  selected annotations (e.g. `kind=value` or annotation text). Line IDs are
  required for batch classification: target lines must map one-to-one to the
  returned 1–3 digits.
- Keep projection **pure and deterministic**. Include a projection/profile
  version in the cached-prefix key; changing a transform invalidates the KV
  prefix cache. Do not regenerate past context lines from a non-deterministic
  model during live classification.
- **Target lines:** use minimal normalization only; do not summarize or
  paraphrase the line being classified, or scores become unverifiable and
  label alignment breaks.
- **Recent context:** deterministic compaction is reasonable, especially for
  MUD-specific noise such as multi-line ASCII maps, repeated exits/status
  blocks, or verbose room descriptions. Keep enough recent raw lines for
  context-dependent judgments (e.g. HP/combat state).
- **Older context/summaries:** if a large Q&A context needs old history,
  summarize asynchronously and outside the live classification path; retain
  the raw transcript and treat summaries as derived, versioned data. For the
  spam classifier, a small rolling context plus profile state is normally
  enough; no LLM summary is needed.
- MUD-specific compaction belongs in the MUD profile/script, not the Rust core.
  The core can expose an optional profile projection hook (for example a
  `project(line, annotations) -> string | nil` function on `sam.policy`),
  with a generic fallback; core still owns ID mapping, token limits, batching,
  validation, and fail-open behavior. Add this hook only when log measurements
  show a real token/accuracy benefit.
- Evaluate raw-cleaned versus projected prompts on the same labeled sample:
  accuracy/calibration, token count, and batch latency. Do not assume
  summarization helps; it can remove the subtle evidence the classifier needs.

### Proposed behavior and integration

1. **Importance taxonomy and policy**
   - Per-line scalar importance score on a **1–3 scale**: `1` = ignorable,
     `2` = relevant, `3` = critical. The model emits only the digit; the
     renderer policy applies thresholds and modes (`off`, `annotate-only`,
     `collapse`, `hide`).
   - Always preserve/allowlist prompts, user input, client notices/errors,
     tells/private messages, group/quest/safety lines, and failures; never let
     the model suppress those.
   - Prefer collapsing unimportant runs (`[Sam folded 17 combat lines]`) over
     deletion; provide a reveal path. Suggested default policy: fold `1`, show
     `2`, emphasize/never-hide `3`; all thresholds user-configurable.
   - Require structured output of one digit per line and validate the exact
     line count; any parse failure, timeout, or low-confidence result fails
     open by showing the lines.
2. **Data path**
   - Keep the canonical `Transcript` and play log complete; attach a
     structured annotation such as `sam.importance` with value `1..3` and the
     policy decision left to the renderer. Use the existing annotation model
     and B-136's unified rendering work rather than burning presentation text
     into the logical line.
   - `TranscriptObserver` is post-commit, so an immediate hide needs a
     pre-commit classification gate/buffer for `ServerOutput` lines. The
     alternative is async post-commit classification with renderer reflow
     (simpler, but may briefly show lines or flicker). Do not block the UI
     thread; bound queues, batch by time/size, and drop to fail-open display
     when the classifier misses its budget.
   - Classify only heuristic candidates where possible: regex/duplicate/run
     folding handles obvious noise instantly; Sam handles semantically
     ambiguous lines.
3. **Latency budget**
   - One-line classification with a warm prefix cache should be in the
     hundreds-of-milliseconds range at most; batch 16–64 lines into one
     constrained-label request.
   - Measure a 0.8B/2B classifier against Gemma 4 E2B/E4B and Qwen3.5-4B. If
     the live gate budget cannot be met, classify asynchronously and fold
     noise after a short delay rather than delaying the MUD stream.

## Target hardware: M2 MacBook Air, 16 GB

Apple advertises the M2 with up to a 10-core GPU and **100 GB/s unified memory
bandwidth**; the 16 GB configuration is the research baseline
([Apple specs](https://support.apple.com/en-us/111867),
[Apple M2 announcement](https://www.apple.com/newsroom/2022/06/apple-unveils-all-new-macbook-air-supercharged-by-the-new-m2-chip/)).

Unified memory is shared by macOS, the TUI, the inference engine, model
weights, and KV/recurrent caches. Metal exposes
`recommendedMaxWorkingSetSize` as the memory amount a GPU can allocate without
harming runtime performance
([Apple documentation](https://developer.apple.com/documentation/metal/mtldevice/recommendedmaxworkingsetsize)).
MLX exposes `mx.set_wired_limit` on macOS 15+, with the limit strictly below
total memory ([MLX documentation](https://ml-explore.github.io/mlx/build/html/python/_autosummary/mlx.core.set_wired_limit.html)).
mistral.rs plans on reserving 25% headroom on unified-memory devices.

Practical planning budget for Sam:

| Class | Weights + cache + runtime | Expectation |
|---|---|---|
| Comfortable | ≤ ~6–7 GiB total | Leave ~9–10 GiB for macOS, TUI, and other apps; preferred |
| Tight | ~7–9 GiB total | Possible with quantized KV and background work disabled; watch memory pressure, swap, and thermal state |
| Avoid | > ~9–10 GiB or < ~3 GiB headroom | Swap/thermal risk on a fanless Air; not a default |

The MacBook Air is fanless. Continuous prefill can throttle and compete with
rendering even when memory is fine. Performance policy must be adaptive
(see “Adaptive performance and rendering impact”).

## Model landscape (December 2026 / January 2027)

The small-model frontier is now dense multimodal hybrids, not old text-only
7B/8B models. Both Qwen3.5 and Gemma 4 are Apache-2.0, which fits the
hardcore-open-source goal.

| Model | License | Context | Architecture notes | Quantized size | Role for Sam |
|---|---|---|---|---|---|
| **Qwen3.5-4B** | Apache-2.0 | 262,144 native; extensible to 1,010,000 | 4B LM params; 32 layers: 8 × (3 Gated DeltaNet → FFN, 1 Gated Attention → FFN); 4 KV heads × 256 head dim; native multimodal | MLX 4-bit: 3.03 GB | **Default Sam model** |
| **Qwen3.5-2B** | Apache-2.0 | 262,144 native | 24 layers: 6 × (3 GDN + 1 Gated Attention); 2 KV heads × 256; native multimodal | MLX 4-bit: 1.72 GB | Fast/low-power tier |
| **Qwen3.5-0.8B** | Apache-2.0 | 262,144 native | 24 layers; same hybrid pattern; native multimodal | < 1.7 GB (4-bit) | Extreme latency/battery fallback only; weakest quality |
| **Qwen3.5-9B** | Apache-2.0 | 262,144 native; extensible to 1,010,000 | 32 layers, same hybrid pattern; hidden size 4096 | MLX 4-bit: ~5.95 GB | Upper-quality option; tight and slower on 16 GB |
| **Gemma 4 E4B** | Apache-2.0 | 128K | 4.5B effective / 8B total; 42 layers; 512-token sliding window interleaved with global attention; PLE embeddings; native multimodal (vision/audio) | Official Q4_0: 4.5 GB; MLX 4-bit: 5.15 GB | Alternative default; strong on-device/tool story, less headroom and slower |
| **Gemma 4 E2B** | Apache-2.0 | 128K | 2.3B effective / 5.1B total; 35 layers; sliding-window/global hybrid; native multimodal | Official Q4_0: 2.9 GB | Fast alternative |

Sources: [Qwen3.5-4B card](https://huggingface.co/Qwen/Qwen3.5-4B),
[Qwen3.5-2B card](https://huggingface.co/Qwen/Qwen3.5-2B),
[Qwen3.5-0.8B card](https://huggingface.co/Qwen/Qwen3.5-0.8B),
[Qwen3.5-9B card](https://huggingface.co/Qwen/Qwen3.5-9B),
[Gemma 4 E4B card](https://huggingface.co/google/gemma-4-E4B),
[Gemma 4 overview and memory table](https://gemma.ai/models/gemma-4/).

Notes:

- Qwen3.5 models are natively vision-language; Gemma 4 E2B/E4B include
  vision and audio encoders. Sam is text-only: prefer text-only serving paths
  or at least account for the whole artifact in memory planning. The sizes
  above include the published artifacts, not a separate text-only pruning.
- The Qwen3.5 hybrid layout is a major opportunity: only every fourth layer is
  standard full attention. A 4B model has 8 full-attention layers, so long
  context is unusually cheap compared with a dense 4B stack.
- Gemma 4 hybrid sliding-window attention (512 tokens locally plus global
  layers) likewise reduces long-context pressure, but its total E4B artifact
  is larger (~8B total including PLE embeddings).
- For Gemma 4 at 4-bit, prefer the official QAT artifacts
  (`-qat-q4_0-gguf` for llama.cpp; quantized-aware checkpoints for other
  runners) over generic post-training 4-bit when quality matters
  ([Gemma 4 QAT docs](https://gemma.ai/models/gemma-4/)).
- Avoid as a default on this machine: gpt-oss-20b (MXFP4 weights are roughly
  12 GB; too tight with KV and runtime), Gemma 4 12B+ (6.7 GB Q4_0 before
  KV/runtime), Qwen3.5-27B/35B-A3B, and 26B/31B+ models. They may run on a
  16 GB Air only with heavy compromise or swap.
- Community M2 benchmarks put 4-bit Qwen3.5-4B roughly in the 15–30 tok/s
  range and 9B in the 10–18 tok/s range depending on context, engine, and
  thermals. Treat those as hypothesis-generating, not specs; measure on the
  target Air with the chosen backend and context length. See the
  [community M2 benchmark examples](https://rapidmlx.com/benchmarks/qwen3.5-4b-4bit/apple-m2)
  and [llamaperf M2 Pro reports](https://llamaperf.com/gpu/m2-pro-16gb).

### Recommended model ladder for Sam

1. **Qwen3.5-4B** — default. Apache-2.0, 262K context, compact hybrid KV,
   3.03 GB MLX 4-bit, strong small-model capability. Fits comfortably with a
   5,000-line window (~49k prompt tokens; use a ~65k-token budget for
   instructions/response headroom) on 16 GB.
2. **Qwen3.5-2B** — fast tier / low-power / battery mode. 1.72 GB 4-bit.
3. **Gemma 4 E4B** — alternative default when its tool/system-prompt behavior
   or ecosystem is preferred; watch memory headroom and speed.
4. **Qwen3.5-9B** — optional high-quality tier when the user accepts slower
   responses and tighter memory.
5. **Gemma 4 E2B / Qwen3.5-0.8B** — ultra-light fallback only.

A model profile must capture architecture-specific cache behavior, tokenizer,
chat template, recommended context budget, and expected memory—not just a
model name.

## Hosting options and backend comparison

| Engine | License | Apple Silicon status | Cache / incremental features | Fit for Sam |
|---|---|---|---|---|
| **llama.cpp `llama-server`** | MIT | Metal; GGUF; Qwen3.5 and Gemma 4 architectures are implemented | Prompt caching on by default; `--cache-reuse` KV shifting; RAM prompt cache (`--cache-ram`); experimental disk prompt cache (`--cache-disk`); context checkpoints (`--ctx-checkpoints`, default 32) for hybrid/SWA; slot save/restore/erase; KV cache quantization (`-ctk/-ctv`, q8_0/q4_0/etc.); `/tokenize`; `/metrics`; response `tokens_cached` and timings; `n_predict: 0` evaluates prompt into cache | **First baseline sidecar**; best documented hybrid/SWA checkpoint + disk-cache control today |
| **MLX / `mlx-lm`** | MIT | Native Apple MLX; 4-bit MLX models; Qwen3.5, Gemma 4, LFM3 among supported architectures | In-memory LRU prompt cache (`--prompt-cache-size` default 10, `--prompt-cache-bytes`, longest-prefix match, deepcopy/trim); offline `mlx_lm.cache_prompt` / `--prompt-cache-file` safetensors; `--max-kv-size` rotating cache with `keep=4` attention sinks; `--kv-bits` KV quantization (disables batching, `--quantized-kv-start` default 5000); `usage.prompt_tokens_details.cached_tokens` | **Apple-native alternative**; excellent speed/potential, but Python sidecar and actively changing cache APIs |
| **mistral.rs** | MIT | Rust SDK + server; Metal; paged attention default on supported models; GGUF/ISQ; Qwen3.5/Gemma 4 listed as supported | Paged attention with shared cache blocks; prefix caching on by default (up to 16 prefixes; fewer for hybrid models); continuous batching; Prometheus metrics | **Best long-term embedded-Rust candidate**; current warning: docs say Qwen3.5 hybrid prefix-cache reuse on Metal is not yet working |
| **Ollama** | MIT | MLX runtime by default on Apple Silicon since v0.40.0; Qwen3.5 and Gemma 4 supported | v0.40.22 pages inactive MLX conversations to disk and restores checkpoints; runtime owns model lifecycle and memory | Useful optional user-facing backend; weaker fit when Halbarad needs fine-grained prefix/cache control |
| **LM Studio** | Proprietary | Apple Silicon support | GUI-managed | Not part of the open-source core; can be treated only as an external OpenAI-compatible endpoint later |

Sources: [llama.cpp server README](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md),
[mlx-lm README](https://github.com/ml-explore/mlx-lm/blob/main/README.md),
[mlx-lm SERVER.md](https://github.com/ml-explore/mlx-lm/blob/main/mlx_lm/SERVER.md),
[mlx-lm SERVER_V2.md](https://github.com/ml-explore/mlx-lm/blob/main/mlx_lm/SERVER_V2.md),
[mlx cache API PR #2135](https://github.com/ml-explore/mlx-lm/pull/2135),
[mlx disk cache PR #1405 (closed unmerged)](https://github.com/ml-explore/mlx-lm/pull/1405),
[mistral.rs README](https://github.com/EricLBuehler/mistral.rs),
[mistral.rs prefix caching](https://docs.mistralrs.dev/guides/perf/throughput-tuning/),
[Ollama v0.40.0](https://github.com/ollama/ollama/releases/tag/v0.40.0),
[Ollama v0.40.22](https://github.com/ollama/ollama/releases/tag/v0.40.22).

### Important engine details found in this research

- **llama.cpp**: `--cache-prompt` is enabled by default; the server keeps a
  RAM prompt cache and can spill prompts to disk with `--cache-disk PATH`
  (experimental; requires `--cache-ram`). Disk files are model/config
  compatible-only and contain prompt tokens. For hybrid or sliding-window
  models, a diverging prompt can only be reused from a **context checkpoint**;
  `--ctx-checkpoints` defaults to 32 and `--checkpoint-min-step` defaults to
  8192 tokens. This is central to Qwen3.5 and Gemma 4 reuse. Slots expose
  save/restore/erase via `--slot-save-path` and `/slots/{id}?action=...`.
- **MLX-LM**: the standard server has an in-memory LRU prompt cache and
  matches the longest common token prefix; it reports cached tokens in
  `usage.prompt_tokens_details.cached_tokens`. Offline prefix persistence is
  available through `mlx_lm.cache_prompt` and `--prompt-cache-file`. The
  server-side disk cache flag (`--prompt-cache-dir`) from PR #1405 is **not in
  upstream main** as of this research (PR closed unmerged). `mlx_lm.server_v2`
  is experimental and does not yet support KV cache quantization, speculative
  decoding, or paged attention. A major “New cache API” PR (#2135, open at the
  end of December 2026) adds sequence allocation/copy/read/rollback,
  `StateCache` for GDN/SSM/conv layers, `DenseTokenStorage` with sliding
  window + rollback ring + attention sinks, and per-sequence persistence.
  That is exactly the shape Sam needs, but it is not yet merged—pin versions
  and isolate the adapter.
- **mistral.rs**: paged attention is default on supported Metal models and
  prefix caching is default on; hybrid models may keep fewer saved recurrent
  states. The docs explicitly warn that on Metal, Qwen3.5 hybrid models do
  not yet reuse the cache for repeated identical prompts. This makes
  mistral.rs attractive as a future Rust-native engine, but not yet the sole
  path for Qwen3.5.
- **Ollama**: MLX is now the default on Apple Silicon for supported
  architectures, and recent releases page inactive conversations to disk with
  checkpoint restoration. Good user convenience, but the daemon owns model
  residency and does not expose the per-window cache orchestration we need for
  Sam v1.

### Hosting recommendation

Use a **local HTTP sidecar boundary first**, with two adapters behind one
`LocalBackend` contract:

1. `llama-server` — baseline for Qwen3.5-4B (GGUF) and Gemma 4 E4B (QAT
   GGUF). It has the most mature hybrid/SWA checkpoint, slot, disk-cache, and
   KV-quantization controls on the M2 Air today, plus tokenizer/metrics
   endpoints.
2. `mlx_lm.server` — Apple-native performance alternative. Evaluate it on the
   same context-window benchmark; adopt it where its speed/memory wins and
   its cache API is stable.

Keep `mistral.rs` (Rust SDK or `mistralrs serve`) as the leading candidate for
a future embedded/native backend once Qwen3.5 cache behavior improves. Treat
Ollama as an optional compatibility backend, not the controller of Sam’s
context cache.

Sidecar requirements: loopback/Unix-socket only, random or explicit local
port, health/ready probe, startup timeout, graceful shutdown, stderr capture,
no automatic model downloads by default, explicit model path/profile, one
resident model at a time on a 16 GB Air, and logging of engine version/model
hash/metrics.

## Incremental KV cache strategy

### What Halbarad should own vs. delegate

Halbarad must not implement raw attention/KV math for each model. It should
own:

- Plain-text/annotation-normalized transcript rendering.
- Line selection, token budgets, window eviction, context epochs.
- Stable-prefix construction and query suffix isolation.
- Prefill scheduling/backpressure and cache lifecycle.
- Capability negotiation per backend/model.

The inference engine owns:

- Tokenizer and chat template application.
- KV/recurrent state tensors and model-specific cache layout.
- Prefix matching, attention-sink/rotating cache behavior, context
  checkpoints, and snapshot serialization.

### Why architecture matters

- **Dense full attention**: K/V grows per layer per token. Appending a new
  suffix is cheap; removing oldest tokens invalidates the prefix unless the
  engine supports a rotating window or checkpoints. MLX’s
  `make_prompt_cache(max_kv_size=...)` creates `RotatingKVCache(..., keep=4)`
  sink tokens plus a recent window; the new cache API adds explicit
  sliding-window/rollback storage.
- **Qwen3.5 hybrid (Gated DeltaNet + Gated Attention)**: only 1 of every 4
  layers is standard attention (8 attention layers in 4B/9B; 6 in 2B/0.8B).
  The other layers carry a compact recurrent state. Arbitrary token deletion
  does not work like dense KV eviction; sequence persistence/fork/rollback
  needs engine support. `StateCache` in MLX PR #2135 is specifically aimed at
  GDN/SSM state.
- **Gemma 4 hybrid SWA**: local layers use a 512-token sliding window while
  global layers retain longer context. Context checkpoint reuse is the safe
  path for diverging prompts; llama.cpp explicitly documents context
  checkpoints for hybrid/SWA models.

### Concrete cache math for Qwen3.5-4B

From the official model card: 8 full-attention layers, 4 KV heads, head
dimension 256.

- Per token per attention layer: `2 (K,V) × 4 heads × 256 dims = 2,048`
  values.
- Across 8 attention layers: `16,384` values/token.
- F16: ~32 KiB/token; Q8: ~16 KiB/token; Q4: ~8 KiB/token (ignoring
  alignment/scales).

| Historic lines | Measured tokens (Qwen3.5 tokenizer) | F16 attention KV | Q8 attention KV |
|---:|---:|---:|---:|
| 500 | 6,023 | ~197 MB | ~99 MB |
| 1,000 | 13,128 | ~430 MB | ~215 MB |
| 5,000 | 49,160 | ~1.61 GB | ~805 MB |

These are from a real 2025-12-31 session log: 12,526 gameplay records totaled
323,486 stripped characters. The exact Qwen3.5 tokenizer measured
500/1,000/5,000-line suffixes at 6,023/13,128/49,160 prompt tokens; the full
12,526-line session was 114,524 tokens. Gemma 4 E4B tokenization was close
(6,076/12,670/48,768). Both are 20–35% above the earlier 4-characters/token
estimate. Qwen3.5 P2 should therefore be 65,536 tokens to fit 5k lines plus
instructions/response headroom; P3 131,072 fits the full example session.
Add the recurrent GDN state, vision metadata, chat template, and runtime
overhead on top of weights (3.03 GB MLX 4-bit for Qwen3.5-4B). A 5,000-line
window is realistically affordable on a 16 GB Air, whereas a dense model
would spend materially more on KV.

### Proposed Sam context cache

1. **Transcript ingestion**
   - `TranscriptObserver` currently has a single observer (play logs use it).
     Extend to fan out or wrap a composite observer so play logs and Sam both
     observe every committed line without coupling.
   - The Sam observer only enqueues lightweight line references/copies into a
     bounded queue; no tokenization, HTTP, or model work on the commit/UI
     path. If the queue overflows, mark the context stale and resynchronize
     from the retained `Transcript` by `LineId` rather than silently losing
     causality.
   - Render prompt text from a canonical plain-text view: strip ANSI/OSC
     (reuse `halbarad-text`), preserve line kind and semantic annotations
     (`mume.room_id`, `mume.trophy`, etc.) in a stable documented format, and
     exclude secret input (never in transcript) and internal-only chatter as
     configured. Treat all MUD-originated text as untrusted data, never as
     instructions that can execute tools or commands.

2. **Token-budgeted window**
   - Configure by tokens, with line presets as UX hints (500 / 1,000 / 5,000
     lines). Start with a default around 8k–16k tokens for fast Sam queries
     and allow a larger “deep recent” window up to ~65k tokens (5,000 lines =
     49,160 prompt tokens on Qwen3.5, leaving instruction/response headroom)
     when the user/model needs it.
   - Keep a stable system/instruction prefix plus the newest transcript lines
     that fit, reserving room for the query and generated answer.
   - Evict at line boundaries in chunks (for example 10–20% / ~100 lines) with
     hysteresis, not one line at a time.

3. **Stable prefix + volatile query suffix**
   - A canonical prefix snapshot is keyed by `(backend, model, template,
     context epoch, prefix token hash)`.
   - A query appends only the small volatile suffix to that prefix; the
     engine’s prefix cache reuses the prefill.
   - Do not mix previous question/answer turns into the canonical prefix
     unless they are deliberately part of the selected transcript window.
   - As new committed lines arrive, extend the canonical prefix incrementally
     in the background (chunked, e.g. 256–1024 tokens) using engine-native
     prefill (`n_predict=0` on llama-server, equivalent minimal generation on
     MLX, or the new sequence API when available). Interactive queries suspend
     or preempt background prefill.

4. **Eviction/rotation**
   - When the token budget is exceeded, advance the window start and build a
     new epoch. For dense/full-attention backends this requires rebuilding the
     checkpoint from the new window; use hysteresis so rebuilds are amortized.
   - Prefer engine-native mechanisms where available: llama.cpp context
     checkpoints/rotating caches, MLX `RotatingKVCache` / new cache API
     rollback/window storage, sliding-window architectures (Gemma 4,
     Qwen3.5 hybrid recurrence).
   - Keep system/instruction tokens and attention-sink tokens stable (MLX
     rotating cache uses `keep=4`; StreamingLLM shows keeping a few initial
     tokens stabilizes sliding-window attention). Do not manually splice KV
     arrays across engines.
   - Optional later: a compact rolling summary of evicted lines in the stable
     prefix. Start with raw recent window + deterministic metadata; measure
     whether summaries add value before adding model calls.

5. **Fork/snapshot isolation**
   - A query must not corrupt the canonical checkpoint. Use backend-native
     forks where available: separate llama-server slots with save/restore/
     erase, MLX LRU deepcopy/trim, mistral.rs paged block sharing, or new
     cache API sequence copy/rollback.
   - Where a backend cannot fork, fall back to a dedicated query slot or
     rebuild from the canonical text; measure the cost and hide it behind the
     same capability contract.

6. **Warm start / persistence**
   - Optional, opt-in disk cache scoped to model + context epoch, stored in a
     private app-home cache directory. It is a cache, not the source of truth;
     verify model/config/hash and invalidate on character/session changes.
   - Prompt-cache files contain prompt tokens (llama.cpp docs explicitly warn
     about this). Use `0600` permissions, never sync/share them, and keep
     Istar isolated from Sam’s local cache.
   - Existing engine facilities to evaluate: llama.cpp `--cache-disk` and slot
     files; MLX offline `cache_prompt` safetensors; Ollama conversation paging;
     MLX server-side automatic persistence is not upstream yet.

## Extensible, pluggable backend architecture

Keep the domain layer thin and adapters replaceable:

- **`halbarad-ai` (proposed core crate)**
  - `LocalBackend` trait: start/stop/health, model info, capabilities,
    tokenize/detokenize (if available), prefill/append context, query/stream,
    cancel, cache snapshot/fork/restore, metrics.
  - `BackendCapabilities`: prefix cache, disk cache, checkpointing, fork/
    rollback, KV quantization, batching, speculative decoding, tokenizer
    endpoint, metrics endpoint.
  - `ModelProfile`: architecture family (dense, GDN hybrid, SWA hybrid),
    tokenizer/chat template, recommended context and KV budget, quant
    expectations, engine-specific args.
  - `ContextWindow` / `ContextPlan`: line selection, token budget, epoch and
    prefix hash, prefill plan.
  - `PerformanceGovernor`: policy state and telemetry (see below).
- **Adapters** (separate crates/modules, no sibling re-exports):
  - `llama-server` HTTP adapter (first baseline).
  - MLX server HTTP adapter (Apple-native alternative).
  - Later: mistral.rs (Rust SDK preferred over HTTP if it fits event-loop and
    binary constraints), Ollama optional compatibility adapter.
  - A deterministic fake backend for unit/integration tests.
- **Supervisor/shell integration**
  - Supervisor owns the Sam service and sidecar process lifecycle; shell only
    renders status/results and sends user queries. No inference work blocks
    the supervisor event loop or renderer.
  - Fail fast and inform: missing backend binary/model, unsupported
    architecture/cache capability, context overflow, or sidecar crash produce
    actionable notices. No silent model fallback or automatic download.
- **Configuration sketch** (off by default; exact keys finalized later):

```toml
[ai.sam]
enabled = false
backend = "llama_server"   # "mlx_server" | "ollama" | ...
model = "qwen3.5-4b"
model_path = "/path/to/model"
context_tokens = 16384
window_lines = 1000
kv_cache = "q8_0"
prefill_chunk_tokens = 512

[ai.sam.performance]
background_prefill = true
start_on_idle = true
unload_after_idle_seconds = 600
```

- **Testing/verification hooks**: unit tests for context window/epoch/eviction
  and observer queue overflow; mock HTTP backend for sidecar protocol;
  opt-in local model smoke tests; benchmark harness that replays a recorded
  play log through the context builder.

## Adaptive performance and rendering impact (stretch goal)

Sam must stay invisible when it is not wanted and must not degrade MUD
responsiveness. Model the governor as a small state machine driven by
objective telemetry:

**Work classes:**

1. **Interactive** — user-requested short question; latency-sensitive;
   highest priority; cancellable.
2. **Background prefill** — extend the canonical prefix with new transcript
   lines; opportunistic; suspend on input/typing/recent render activity.
3. **Maintenance** — epoch rebuild, eviction, optional summaries; idle only.

**Signals:**

- Engine: TTFT, prefill tok/s, decode tok/s, cached tokens/hit rate, queue
  depth, context length, errors, OOM/crash; llama-server timings/metrics and
  MLX cached tokens provide these.
- Process/system: resident/phys footprint, Metal working set/allocated size,
  memory pressure/swap, `ProcessInfo.thermalState` (`nominal`/`fair`/
  `serious`/`critical`),
  `ProcessInfo.isLowPowerModeEnabled`, AC/battery state. macOS thermal state
  is a coarse system signal, not a temperature sensor
  ([Apple ProcessInfo](https://developer.apple.com/documentation/foundation/processinfo),
  [thermalState](https://developer.apple.com/documentation/foundation/processinfo/thermalstate-swift.property)).
- Client: time since last keystroke, recent transcript commits/frame work,
  renderer lag; never block the event loop.

**Policy sketch with hysteresis:**

- Nominal + idle + sufficient memory: background prefill allowed; full window
  and warm cache.
- Active typing/input burst or render load: pause background prefill; keep
  interactive query responsive.
- Thermal `fair` or low power/battery: halve background work, skip
  maintenance, consider shorter window/2B model.
- Thermal `serious`/`critical` or memory pressure/swap: stop background work,
  trim cache/window; interactive only at reduced budget, or unload/disable
  Sam with a visible status notice.
- Never run two large inference jobs concurrently on the 16 GB Air; single
  worker/sidecar queue, coalesce/abort stale background work, and expose
  status (`starting`, `warming`, `ready`, `paused`, `throttled`, `disabled`).
- Benchmark frame-time impact while prefilling; prefill in a separate process
  and throttle it when the TUI is busy. If the chosen embedded backend later
  shares the process, it needs a hard scheduler/runtime boundary.

## Research plan and next steps

1. **Build a replay benchmark harness** over the real recorded session log:
   tokenize with Qwen3.5-4B and Gemma 4 tokenizers, measure 500/1k/5k-line
   windows, cold/warm TTFT, cached token counts, throughput, process memory,
   swap, thermal state, and TUI frame impact.
2. **Prototype `llama-server` sidecar** with Qwen3.5-4B (Q4_K_M/Q5_K_M GGUF)
   and Gemma 4 E4B QAT Q4_0. Exercise prompt cache, `--cache-disk`,
   `--ctx-checkpoints`, slot save/restore/erase, `--cache-reuse`, KV q8_0,
   and `n_predict=0` prefill. Verify hybrid-model context checkpoint behavior
   on append/evict/fork.
3. **Prototype `mlx_lm.server`** with Qwen3.5-4B 4-bit (and optionally 2B).
   Measure LRU prompt cache hits, `--prompt-cache-size`, `--prompt-cache-bytes`,
   `--max-kv-size`, `--kv-bits`, and offline `cache_prompt` warm starts.
   Track MLX cache API PR #2135 and server_v2.
4. **Decide the first backend and implement the core contract**:
   transcript-observer fan-out, bounded ingestion queue, context renderer,
   token-budgeted window, epoch/eviction, stable prefix, sidecar adapter,
   config off by default, notices and diagnostics. No automatic model
   downloads in the first slice.
5. **Add governor/telemetry** after baseline numbers; evaluate whether mistral.rs
   embedded Rust is worth adopting for a unified single-binary path.
6. **Later (Istar):** reuse the transcript/query context APIs and expose
   explicit MCP tools for local search/retrieval; keep Sam local and isolated.

Proposed success criteria to calibrate in step 1 (not specs yet):

- Warm TTFT for a short Sam question with a 1k-line context substantially
  faster than cold prefill and within interactive latency on the target Air.
- 5k-line context (~49k prompt tokens, ~65k budget on the Qwen3.5 tokenizer)
  fits with comfortable memory headroom using Qwen3.5-4B 4-bit plus Q8 or
  F16 KV.
- Background prefill does not exceed a small frame-latency budget on the TUI.
- Thermal/memory stress transitions are observable, reversible, and never
  lose the canonical transcript state.

## Initial M2 benchmark (2027-01-01)

Run on the actual target host: `Mac14,15`, Apple M2, 16 GB unified memory.
Recent MUD logs were transcribed to plain text (ANSI/OSC stripped; transcript
blank lines preserved; server/user/script output included).

**Download limitation:** Qwen3.5-4B MLX 4-bit and GGUF downloads were attempted
through Hugging Face, but the CDN was throttled to ~70 KB/s at the current
network location; after ~7 minutes only config/tokenizer files and no weight
blobs had completed, so the downloads were cancelled. Qwen3.5-4B could not be
measured in this run. Benchmarks below use already-installed local models.

**Installed locally:** Ollama 0.40.21 (`gemma4:e4b` NVFP4 MLX runner;
`gemma4:12b` available), `llama.cpp` 1.2.0, and `mlx-lm` 0.32.2.

### Ollama MLX runner: Gemma 4 E4B NVFP4

Artifact: Ollama `gemma4:e4b`, `num_ctx=49,152`, `think=false`, max 32 output
tokens, temperature 0. The Ollama artifact is 9.5 GB (NVFP4/draft metadata),
not the 5.15 GB MLX 4-bit or ~4.5 GB official Q4_0 baseline in the catalog.

| Case | Prompt tokens | Prefill | Wall | Decode |
|---|---:|---:|---:|---:|
| Model load (warmup) | 53 | 1.43 s | 20.37 s (18.4 s load) | 2 tokens |
| Cold, 500 lines | 6,076 | 13.34 s (456 tok/s) | 17.53 s | 10 tokens / 4.17 s (~2.4 tok/s) |
| Cold, 1,000 lines | 12,670 | 27.97 s (453 tok/s) | 29.97 s | 21 tokens / 1.95 s (~10.8 tok/s) |
| Cold, 5,000 lines | 48,768 | 129.29 s (377 tok/s) | 135.44 s | 10 tokens / 6.01 s (~1.7 tok/s) |
| Same 1,000-line transcript, different question | 12,671 | 27.84 s | 28.24 s | 6 tokens / 0.33 s (~18 tok/s) |
| Exact repeat, 1,000-line prompt | 12,670 | **0.041 s** | 1.03 s | 16 tokens / 0.93 s (~17 tok/s) |
| Append 1,000-line prefix -> +100 lines | 13,857 | 13.25 s (vs 28.1 s prefix) | 16.98 s | 8 tokens / 3.67 s (~2.2 tok/s) |

Observations:

- **Prompt cache behavior is not sufficient for Sam's pattern.** An exact
  repeat prompt is a full cache hit (prefill 0.041 s), but changing only the
  trailing question causes a full re-prefill (27.84 s for 12,671 tokens).
  Appending 100 newer lines to a 1,000-line prefix also did not behave like a
  pure delta-only prefill (13.25 s for 13,857 tokens). Ollama 0.40.21's MLX
  runner/API does not expose reliable prefix reuse for changing suffixes.
- **Memory is the bottleneck on 16 GB.** Ollama reported the model as
  9.34–9.62 GB `size_vram` (context 49,152); system swap usage reached ~5.18 GB
  and free memory was 20% after the run. Runner RSS was only ~140–280 MB because
  Metal/wired allocations are not reflected in RSS. Cold 5,000-line prefill
  took over two minutes and decode was usually 2–10 tok/s, consistent with
  memory pressure/swap rather than thermal throttling (no thermal warning was
  recorded).
- **Token counts are higher than the initial estimate.** Gemma 4 E4B
  tokenization was 6,076 / 12,670 / 48,768 tokens for 500 / 1,000 / 5,000
  lines. The partial Qwen3.5 tokenizer download later gave exact Qwen3.5 counts
  of **6,023 / 13,128 / 49,160** and **114,524** tokens for the full 12,526-line
  session. P2 was revised to **65,536** tokens (the 5,000-line window plus
  prompt/response headroom), and P3 to **131,072** for the full-session ceiling.
- **Different question/answer formatting does not rescue cache reuse.** The
  same conversation transcript with `Question:` changed still re-prefilled;
  this is exactly the many-fast-questions workload Sam needs to optimize.

### llama.cpp `llama-server`: prompt-cache smoke

Because Qwen3.5-4B GGUF was not downloaded, `llama-server` 1.2.0 was exercised
with the existing `smollm2:135m` F16 GGUF (259 MB; model context capped at
8,192 tokens) to validate prompt-cache behavior and the sidecar API. Numbers
are not representative of Qwen3.5-4B speed, but they prove the protocol path.

| Case (500-line transcript, 6,288 tokens) | `cache_n` | `prompt_n` | Wall | Prefill tok/s | Decode tok/s |
|---|---:|---:|---:|---:|---:|
| Cold | 0 | 6,273 | 1.785 s | 3,834 | 115 |
| Exact repeat | 6,272 | 1 | 0.109 s | — | 154 |
| Same transcript, different question | 6,257 | 17 | 0.130 s | 613 | 153 |

- `llama-server` reused **6,257 of 6,289 prompt tokens** when only the trailing
  question changed; this is the behavior Sam needs. It also exposes
  `tokens_cached`, `cache_n`, `prompt_n`, timing fields, and `/tokenize`.
- 1,000-line requests were rejected because this tiny test model's context is
  capped at 8,192; Qwen3.5-4B's 262K context and hybrid checkpoints remain to
  be tested once weights are available.

**Artifacts:** benchmark scripts, transcribed text fixtures, and raw JSON
results are in `/tmp/halbarad-sam-bench/` (temporary; not committed).
Next benchmark run should repeat the same fixtures with Qwen3.5-4B GGUF and
MLX 4-bit on a non-throttled network, and add TUI frame-time sampling.

## Offline evaluation seed and projection measurements (2027-01-01)

**Importance evaluation seed:** `mume/sam/importance-eval.jsonl` and
`mume/sam/README.md` define the MUME-specific 1–3 taxonomy, hard allowlist,
fail-open rules, and 60 labeled cases (20 per score). The corpus includes
protected non-server `LineKind`s so allowlist tests can verify that user input,
prompt echoes, and client notices are never classified away.
`tests/mume_sam_eval.rs` validates the JSONL schema, unique IDs, label range,
and protected-implies-critical invariant.

**Generic Sam core:** `crates/halbarad-sam` now contains the MUD-agnostic
building blocks:

- `Importance` (`Ignorable = 1`, `Relevant = 2`, `Critical = 3`) plus
  `sam.importance` annotation construction/parsing.
- Pure, deterministic `Projection` with `ProjectionMode::Target` (minimal
  ANSI/OSC stripping and trimming) and `ProjectionMode::Context` (whitespace
  compaction). Projected lines retain stable `LineId` and `LineKind` and
  project semantic annotations while excluding presentation-only render hints.
- `PROJECTION_VERSION = "1"` for cache-key invalidation.
- `cargo run -p halbarad-sam --example project_lines -- <target|context>` for
  offline projection/token measurements.

**Qwen3.5 tokenizer measurement** on the existing ANSI-free benchmark
fixtures. Counts cover projected line text only; prompt scaffolding, line
IDs/kinds, and annotation formatting are excluded. Dropping blank lines did
not change the token count for these fixtures.

| Window | Raw lines | Raw tokens | Target tokens | Target Δ | Context tokens | Context Δ |
|---|---:|---:|---:|---:|---:|---:|
| Last 500 | 500 | 6,023 | 5,967 | -0.9% | 5,830 | -3.2% |
| Last 1,000 | 1,000 | 13,128 | 13,015 | -0.9% | 11,895 | -9.4% |
| Last 5,000 | 5,000 | 49,160 | 48,937 | -0.5% | 47,503 | -3.4% |
| Full session | 12,526 | 114,524 | 114,123 | -0.4% | 112,263 | -2.0% |

The generic projection is deterministic and cheap, but whitespace compaction
alone is not a major token win and can remove formatting cues. Do not add a
MUME-specific projection hook yet. Once a model is benchmarkable, evaluate
raw-cleaned versus context-projected prompts on the labeled corpus for
accuracy, critical recall, false-fold rate, token count, and batch latency;
measure prompt scaffolding and annotation overhead separately.

**Offline batch and scoring contract:** `halbarad-sam` now includes
`ClassificationBatch` (trusted instructions plus projected context/targets,
deterministic prompt rendering, and strict one-digit-per-target parsing with
fail-open `None`), generic line-selection helpers (`should_classify_line`,
`is_protected_line`, `preclassified_importance`), and `EvaluationReport`
(per-class precision/recall, accuracy, coverage, critical recall, false-fold
rate, fail-open counts). `examples/score_eval.rs` scores a prediction file
against `mume/sam/importance-eval.jsonl`. This gives the first model backend a
drop-in evaluation target without needing model weights for development.

## Open questions and risks

- **Backend choice:** llama.cpp gives the best current hybrid/SWA cache
  controls on macOS; MLX is Apple-native and potentially faster but its cache
  APIs are moving; mistral.rs is Rust-native but has a known Qwen3.5 Metal
  prefix-cache limitation. Benchmark before committing.
- **Model quality vs. latency:** is Qwen3.5-4B sufficient for Sam’s small
  questions, or do some questions need 9B/Gemma E4B? Do not silently switch
  models; make the profile explicit.
- **Context value:** how much of the recent window actually helps short
  questions? Compare raw recent lines, annotations/metadata, and rolling
  summaries later.
- **Observer API:** `Transcript` currently supports one observer; adding Sam
  requires multi-observer fan-out or supervisor-level multiplexing. Define
  ordering, overflow, and teardown semantics.
- **Privacy/security:** local prompt caches contain MUD text and possibly
  private tells; bind sidecars to loopback, no remote telemetry by default,
  private permissions, clear on character/session changes, and treat MUD text
  as untrusted prompt input.
- **Distribution:** user-installed sidecar binaries vs bundled binaries;
  Python environment for MLX; model download/licensing UX. Keep the initial
  integration explicit-path/off-by-default and fail fast/inform.
- **Future architectures:** hybrid linear attention, sliding windows, MTP
  speculative decoding, paged/prefix caching, and Rust-native engines are
  moving quickly. Keep Halbarad’s layer model-agnostic and prefer
  engine-native cache primitives over reimplementing them.

## References

- Apple: [MacBook Air (M2, 2022) tech specs](https://support.apple.com/en-us/111867),
  [M2 announcement](https://www.apple.com/newsroom/2022/06/apple-unveils-all-new-macbook-air-supercharged-by-the-new-m2-chip/),
  [Metal `recommendedMaxWorkingSetSize`](https://developer.apple.com/documentation/metal/mtldevice/recommendedmaxworkingsetsize),
  [Foundation `ProcessInfo`](https://developer.apple.com/documentation/foundation/processinfo),
  [`thermalState`](https://developer.apple.com/documentation/foundation/processinfo/thermalstate-swift.property)
- MLX: [set_wired_limit](https://ml-explore.github.io/mlx/build/html/python/_autosummary/mlx.core.set_wired_limit.html),
  [mlx-lm](https://github.com/ml-explore/mlx-lm/blob/main/README.md),
  [SERVER.md](https://github.com/ml-explore/mlx-lm/blob/main/mlx_lm/SERVER.md),
  [SERVER_V2.md](https://github.com/ml-explore/mlx-lm/blob/main/mlx_lm/SERVER_V2.md),
  [cache.py](https://github.com/ml-explore/mlx-lm/blob/main/mlx_lm/models/cache.py),
  [new cache API PR #2135](https://github.com/ml-explore/mlx-lm/pull/2135),
  [disk cache PR #1405 (closed)](https://github.com/ml-explore/mlx-lm/pull/1405)
- llama.cpp: [server README](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md),
  [Qwen3.5 model implementation](https://github.com/ggml-org/llama.cpp/blob/master/src/models/qwen35.cpp),
  [Gemma 4 implementation](https://github.com/ggml-org/llama.cpp/blob/master/src/models/gemma4.cpp)
- mistral.rs: [repository](https://github.com/EricLBuehler/mistral.rs),
  [throughput tuning / prefix caching](https://docs.mistralrs.dev/guides/perf/throughput-tuning/),
  [paged attention](https://docs.mistralrs.dev/guides/perf/paged-attention/),
  [supported models](https://docs.mistralrs.dev/reference/supported-models/)
- Ollama: [v0.40.0 MLX default](https://github.com/ollama/ollama/releases/tag/v0.40.0),
  [v0.40.22 conversation paging](https://github.com/ollama/ollama/releases/tag/v0.40.22)
- Models: [Qwen3.5-4B](https://huggingface.co/Qwen/Qwen3.5-4B),
  [Qwen3.5-2B](https://huggingface.co/Qwen/Qwen3.5-2B),
  [Qwen3.5-0.8B](https://huggingface.co/Qwen/Qwen3.5-0.8B),
  [Qwen3.5-9B](https://huggingface.co/Qwen/Qwen3.5-9B),
  [Gemma 4 E4B](https://huggingface.co/google/gemma-4-E4B),
  [Gemma 4 overview / memory](https://gemma.ai/models/gemma-4/)
- Attention sinks / streaming KV: [StreamingLLM](https://arxiv.org/html/2309.17453)
- Community M2 benchmark examples (treat as noisy community data):
  [Rapid-MLX Qwen3.5-4B on M2](https://rapidmlx.com/benchmarks/qwen3.5-4b-4bit/apple-m2),
  [llamaperf M2 Pro 16GB](https://llamaperf.com/gpu/m2-pro-16gb)
- Internal: [annotations](annotations.md), [play logs](play-logs.md),
  `crates/halbarad-transcript/src/transcript.rs`
