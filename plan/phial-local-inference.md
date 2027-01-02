# Phial: Pluggable Local Inference Research

**Status:** active research / proposal
**Last updated:** 2027-01-02
**Branch:** `feat/phial-local-inference`
**Active baseline:** **Gemma 4 E2B QAT GGUF / llama.cpp** — current Phial
leader for all future inference testing, using the P9 prompt with a **32-line
working context** (94.1% on the 512-case v2 draft; 10.47 lines/s in the
L32 context sweep; rollover engineering is explicitly in scope; see
`plan/phial-hillclimb.md`).
**Related:** `plan/phial-hillclimb.md` (prompt experiments),
`plan/phial-models.md` (semi-retired reference), `plan/backlog.md` B-011,
B-136, `plan/annotations.md`, `plan/play-logs.md`,
`plan/archive/architecture-iter1.md`
**Supersedes:** the deleted `plan/ai-model-thinking.md` (iteration-1 model-role note)

## Direction

Two AI levels for Halbarad:

- **Phial** — local, on-device, always with you. It consumes committed
  `TranscriptLine`s through the transcript/observer model, maintains a
  bounded sliding context window, and keeps a warm prefill cache for many fast,
  small questions. Phial is local-only and never auto-executes MUD commands.
- **Istar** — remote, agentic, high-powered. It cannot carry the whole
  transcript, so it will use explicit tools/MCP to search and query context.

This document is about **Phial** only. Istar remains a separate, explicit,
opt-in boundary.

Non-goals:

- No GPU maxxing and no single-model lock-in.
- No requirement that users own a high-memory or discrete-GPU machine.
- No silent network calls for Phial.
- No raw KV-tensor manipulation in Halbarad unless engine APIs prove
  insufficient. Halbarad owns context planning and cache orchestration; the
  inference engine owns model tensors, attention/recurrent state, tokenization,
  and chat templates.
- No automatic execution of model suggestions.

Everything selected below is open source software with open weights
(Apache-2.0 or MIT).

## Primary use case: AI-powered spam reduction

Phial's first high-value job is not open-ended Q&A: during spammy sessions,
classify each MUD output line (or burst) by importance so the renderer can
collapse/hide noise without losing the logical transcript.

This is a much better fit for lightweight local inference than chat:

- Many tiny decisions, not long generations: one constrained priority digit
  per line on a **1–4 scale** (`1` = important, `2` = normal, `3` =
  background, `4` = ignorable), so output cost is 1 token per line rather than
  a sentence.
- Classification usually needs only local context — current room/combat,
  recent lines, player state — not the full 5,000-line window. A small cached
  rolling context plus a new line is enough; a larger Phial context is for
  richer questions.
- Batches are natural: lines arrive in bursts (the 55-minute sample session
  emitted 10,569 server lines, ~3.2 lines/s average with much higher bursts),
  so one request can classify a chunk and amortize latency.
- Constrained output, no tools, no free-form generation, no prompt-injection
  action surface. Treat MUD text as untrusted data and fail open: if Phial is
  slow, unavailable, or uncertain, show the line.
- The smallest models may be sufficient. Use the fast tier (0.8B/2B) for the
  classifier; 4B decoding is usually too slow for a live pre-commit gate
  unless requests are batched/parallelized.

### MUD-agnostic boundary

Keep the Rust core strictly MUD-agnostic:

- `halbarad-*` owns generic mechanics: transcript observation, context
  assembly, batching/queueing, backend calls, output validation, fail-open,
  generic `Importance` values (`1..4`), and renderer threshold policy. Script
  annotations are deferred (see the Luau follow-up).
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

### PhialDisposition (v1)

`PhialDisposition` is the generic pre-model routing decision. In v1 it is
defined solely from `LineKind` and `is_blank`; there is no annotation or
profile-script input yet:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhialDisposition {
    Exclude,
    ContextOnly,
    NeedsModel,
}

impl PhialDisposition {
    pub fn from_line(line: &TranscriptLine) -> Self {
        if line.is_blank() {
            return Self::Exclude;
        }
        match line.kind() {
            LineKind::ServerOutput => Self::NeedsModel,
            LineKind::ClientNotice { .. } | LineKind::ClientBanner => Self::Exclude,
            LineKind::ServerPromptEcho
            | LineKind::UserInput
            | LineKind::ScriptOutput => Self::ContextOnly,
        }
    }
}
```

- Blankness is checked before kind. Blank lines remain in the transcript and
  play log, but never enter Phial context and never reach the model.
- `ClientNotice` and `ClientBanner` lines are also excluded from Phial context
  and model input; they remain visible in the transcript and UI. `Exclude`
  controls Phial input only, not display.
- `ServerPromptEcho`, `UserInput`, and `ScriptOutput` are context-only:
  included in model context, never classified; folding/protection policy is
  deferred.
- Non-blank `ServerOutput` lines are model candidates. The candidate is pushed
  into context before inference; model results and fail-open behavior are
  separate from disposition.
- Prompt snapshots that are recorded as `ServerOutput` are `NeedsModel` under
  v1. Profile-driven prompt handling is deferred with the Luau work below.
- There is no `Resolved` disposition yet; deterministic preclassification is
  deferred with script annotations.

### Follow-up: Luau profile API and heuristic annotations (deferred)

**Intended future Luau-based heuristic annotations:** not part of v1 or the
current pure quality-eval phase. Once the core `LineKind`/`is_blank` path and
quality loop work, a MUD script should be able to attach deterministic
heuristic annotations (for example preclassifying a `ServerOutput` line or
providing protection/allowlist overrides) before model classification. Until
then, `dispose()` ignores all annotations and quality labels are pure model
outputs.

Keep the planned API small; existing script APIs already cover MUD heuristics
and state:

- Existing triggers (`trigger`, `trigger_literal`, `trigger_glob`) express
  MUD-specific patterns.
- Planned line mutation `out:annotate({ kind = "phial.importance", value = 1 | 2 | 3 | 4 })`
  lets a MUD script assign deterministic priority scores (`1` important,
  `2` normal, `3` background, `4` ignorable), flag/protect critical lines
  later, or force-fold obvious noise. Phial skips model classification for
  lines that already have a valid annotation once this follow-up lands.
- Existing `gmcp`/`gmcp.receive`, `out:is_prompt()`, and ambient
  `context.annotate` APIs remain the MUD state and metadata sources.

Add one small profile API, with MUD semantics supplied by Luau:

```lua
phial.policy({
    instructions = [=[ ... MUD-specific 1-4 rubric, examples, allowed/denied categories ... ]=],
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
  guidance for the 1–4 scale. Core wraps it as trusted instructions and treats
  transcript lines as untrusted data.
- `context` (optional function): returns a bounded JSON-serializable table of
  current MUD state to include in the classifier prompt; core owns limits,
  validation, and serialization. Called when a classification batch is built;
  errors or invalid values fail open.
- `phial.policy` is generation-owned like other registrations: reload replaces
  it, failed reload keeps the old policy, `/reset` clears it. Proposed v1 rule:
  one active policy per session; duplicate registration from another script is
  rejected with a clear script error. (Revisit if multiple MUD profiles must
  compose.)
- Batching, timing, timeouts, label parsing, fail-open behavior, future
  annotation validation, and renderer thresholds stay in the Rust core.
- No async Lua callback API is needed for v1: deterministic scoring uses
  existing trigger annotations, while core batches remaining lines. A future
  `phial.on_score`/result callback can be added only if a MUD script needs to
  react to model scores directly.

Pipeline ordering matters for the follow-up: script triggers must run and
attach deterministic annotations before the Phial gate inspects/classifies a
`ServerOutput` line. The follow-up may add a script-provided
`phial.disposition` annotation and a `Resolved(Importance)` disposition, with
the core validating and enforcing structural invariants (blank/non-server
lines cannot be overridden). Until then, `dispose()` ignores all annotations.

### Model context projection (alternate rendering)

Treat the model prompt as a **third rendering surface**, separate from terminal
rendering and play-log records:

- `TranscriptLine` stays the canonical logical line. Play logs keep it intact;
  the renderer shows it; Phial gets a **model-only projection** built from it.
  Never mutate the transcript to make a summary; projections can be recomputed,
  versioned, and audited.
- A generic core projection should strip ANSI/OSC, normalize line endings and
  whitespace, preserve line kind and a stable line ID, and optionally project
  selected annotations (e.g. `kind=value` or annotation text). Line IDs are
  required for batch classification: target lines must map one-to-one to the
  returned 1–4 digits.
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
  `project(line, annotations) -> string | nil` function on `phial.policy`),
  with a generic fallback; core still owns ID mapping, token limits, batching,
  validation, and fail-open behavior. Add this hook only when log measurements
  show a real token/accuracy benefit.
- Evaluate raw-cleaned versus projected prompts on the same labeled sample:
  accuracy/calibration, token count, and batch latency. Do not assume
  summarization helps; it can remove the subtle evidence the classifier needs.

### Proposed behavior and integration

1. **Priority taxonomy and policy**
   - Current eval direction is pure model quality on a **1–4 priority scale**:
     `1` = important, `2` = normal, `3` = background, `4` = ignorable. The
     model emits only the digit; renderer thresholds/modes (`off`,
     `annotate-only`, `collapse`, `hide`) are downstream.
   - Protection/hard allowlist and MUD-specific heuristic annotations are
     deferred to future Luau/MUD policy; current quality evaluation does not
     apply or score protection.
   - Prefer collapsing ignorable runs (`[Phial folded 17 combat lines]`) over
     deletion; provide a reveal path. Suggested future default policy:
     highlight `1`, show `2`, de-emphasize/condense `3`, fold `4`; all
     thresholds user-configurable.
   - Require structured output of one digit (1–4) per line and validate the
     exact line count; any parse failure, timeout, or low-confidence result is
     unclassified/fail-open by showing the lines.
2. **Data path**
   - Keep the canonical `Transcript` and play log complete; the eventual
     structured annotation can carry `phial.importance` value `1..4` (future
     Luau/manual annotation work), with the policy decision left to the
     renderer. Use the existing annotation model and B-136's unified rendering
     work rather than burning presentation text into the logical line.
   - `TranscriptObserver` is post-commit, so an immediate hide needs a
     pre-commit classification gate/buffer for `ServerOutput` lines. The
     alternative is async post-commit classification with renderer reflow
     (simpler, but may briefly show lines or flicker). Do not block the UI
     thread; bound queues, batch by time/size, and drop to fail-open display
     when the classifier misses its budget.
   - Classify only heuristic candidates where possible: regex/duplicate/run
     folding handles obvious noise instantly; Phial handles semantically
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

Practical planning budget for Phial:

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

| Model | License | Context | Architecture notes | Quantized size | Role for Phial |
|---|---|---|---|---|---|
| **Qwen3.5-4B** | Apache-2.0 | 262,144 native; extensible to 1,010,000 | 4B LM params; 32 layers: 8 × (3 Gated DeltaNet → FFN, 1 Gated Attention → FFN); 4 KV heads × 256 head dim; native multimodal | MLX 4-bit: 3.03 GB | **Default Phial model** |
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
  vision and audio encoders. Phial is text-only: prefer text-only serving paths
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

### Recommended model ladder for Phial

**Current working leader (2027-01-01): Gemma 4 E2B QAT GGUF on llama.cpp.**
Chosen on quality-adjusted speed: 9.56 lines/s at 512 lines with 98.58%
measured prefix-cache reuse; all near-term Phial testing uses this baseline
unless a comparison is explicitly called out. This supersedes the earlier
Qwen3.5-4B default for current experiments.

1. **Gemma 4 E2B QAT GGUF / llama.cpp** — current working leader. 3.35 GB
   official QAT artifact; 9.56 lines/s at 512 lines; official hybrid
   local/global cache works in llama.cpp (98.6% cache hit); v2 4-class
   quality eval pending.
2. **Gemma 4 E4B QAT GGUF / llama.cpp** — quality alternative. 4.9 GB;
   3.73 lines/s at 512 lines; ~2.6x slower than E2B; keep available for
   corrected-corpus quality checks. E4B MLX 4-bit append scored 3.25 lines/s,
   below E4B GGUF on speed.
3. **Qwen3.5-2B MLX 4-bit** — fast / quality challenger. 5.51 lines/s at 512
   lines with append-only cache; needs a fresh v2 quality eval before
   promotion.
4. **Qwen3.5-4B** — quality-capable but rolling-context cache-limited in the
   tested engines; 2.49 lines/s at 512 with append-only MLX, and poor cache
   reuse in rolling llama.cpp trials. Keep as a comparison model, not the
   active test default.
5. **Qwen3.5-0.8B** — ultra-light fallback only; prior quality runs were
   below the 2B/4B/Gemma tiers.
6. **Qwen3.5-9B / 12B+ models** — optional quality experiments only when
   memory and latency allow; not near-term Phial defaults.

A model profile must capture architecture-specific cache behavior, tokenizer,
chat template, recommended context budget, and expected memory—not just a
model name.

## Hosting options and backend comparison

| Engine | License | Apple Silicon status | Cache / incremental features | Fit for Phial |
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
  That is exactly the shape Phial needs, but it is not yet merged—pin versions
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
  Phial v1.

### Hosting recommendation

Use a **local HTTP sidecar boundary first**, with two adapters behind one
`LocalBackend` contract:

1. `llama-server` — baseline for the current leader **Gemma 4 E2B QAT GGUF**
   and the E4B QAT GGUF comparison. It has the most mature hybrid/SWA
   checkpoint, slot, disk-cache, and KV-quantization controls on the M2 Air
   today, plus tokenizer/metrics endpoints; measured 98.6% prefix-cache reuse
   for the 512-line Gemma loop.
2. `mlx_lm.server` — Apple-native performance alternative, but stock 0.32.2
   cannot reuse wrapped sliding-window/hybrid prefix caches (`RotatingKVCache`
   becomes non-trimmable; MLX E2B fell to 0.48 lines/s at 512 lines). Do not
   adopt stock `mlx_lm.server` for Phial's rolling context; an append-only
   cache sidecar/prototype works (8.58 lines/s E2B) but requires owning cache
   state outside the stock server.

Keep `mistral.rs` (Rust SDK or `mistralrs serve`) as the leading candidate for
a future embedded/native backend once Qwen3.5 cache behavior improves. Treat
Ollama as an optional compatibility backend, not the controller of Phial’s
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

### Proposed Phial context cache

1. **Transcript ingestion**
   - `TranscriptObserver` currently has a single observer (play logs use it).
     Extend to fan out or wrap a composite observer so play logs and Phial both
     observe every committed line without coupling.
   - The Phial observer only enqueues lightweight line references/copies into a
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
     lines). Start with a default around 8k–16k tokens for fast Phial queries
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
     Istar isolated from Phial’s local cache.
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
  - Supervisor owns the Phial service and sidecar process lifecycle; shell only
    renders status/results and sends user queries. No inference work blocks
    the supervisor event loop or renderer.
  - Fail fast and inform: missing backend binary/model, unsupported
    architecture/cache capability, context overflow, or sidecar crash produce
    actionable notices. No silent model fallback or automatic download.
- **Configuration sketch** (off by default; exact keys finalized later):

```toml
[ai.phial]
enabled = false
backend = "llama_server"   # "mlx_server" | "ollama" | ...
model = "qwen3.5-4b"
model_path = "/path/to/model"
context_tokens = 16384
window_lines = 1000
kv_cache = "q8_0"
prefill_chunk_tokens = 512

[ai.phial.performance]
background_prefill = true
start_on_idle = true
unload_after_idle_seconds = 600
```

- **Testing/verification hooks**: unit tests for context window/epoch/eviction
  and observer queue overflow; mock HTTP backend for sidecar protocol;
  opt-in local model smoke tests; benchmark harness that replays a recorded
  play log through the context builder.

## Adaptive performance and rendering impact (stretch goal)

Phial must stay invisible when it is not wanted and must not degrade MUD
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
  Phial with a visible status notice.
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
   explicit MCP tools for local search/retrieval; keep Phial local and isolated.

Proposed success criteria to calibrate in step 1 (not specs yet):

- Warm TTFT for a short Phial question with a 1k-line context substantially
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

- **Prompt cache behavior is not sufficient for Phial's pattern.** An exact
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
  this is exactly the many-fast-questions workload Phial needs to optimize.

### Qwen3.5-4B GGUF on llama.cpp: context and cache

Artifact: `unsloth/Qwen3.5-4B-GGUF` `Qwen3.5-4B-Q4_K_M.gguf`
(2,740,937,888 bytes / 2.74 GB). Engine: llama.cpp `llama-server` 1.2.0
(build 13368), ctx 65,536, one slot, `--cache-prompt --cache-ram 2048
--ctx-checkpoints 32`, reasoning off, temperature 0, max 32 output tokens.
Prompt: system message plus transcript and trailing question in a user
message. Server load-to-health 2.56 s; peak RSS 7,026 MB (runner RSS
5,803 MB).

| Case | Prompt tokens | `cache_n` | Prefill | Wall | Decode |
|---|---:|---:|---:|---:|---:|
| Cold, 500 lines | 6,088 | 38 | 20.83 s (290 tok/s) | 21.44 s | 16 tok / 0.59 s (25.4 tok/s) |
| Same 500 lines, different question | 6,089 | **5,572** | 1.96 s (264 tok/s) | 3.15 s | 31 tok / 1.19 s (25.1 tok/s) |
| Exact repeat, 500 lines | 6,088 | **6,084** | 0.072 s | 0.67 s | 16 tok / 0.59 s (25.3 tok/s) |
| Cold, 1,000 lines | 13,193 | 38 | 49.74 s (264 tok/s) | 50.47 s | 17 tok / 0.70 s (22.9 tok/s) |
| Same 1,000 lines, different question | 13,194 | **12,677** | 2.39 s (216 tok/s) | 3.09 s | 17 tok / 0.68 s (23.4 tok/s) |
| Exact repeat, 1,000 lines | 13,193 | **13,189** | 0.086 s | 0.79 s | 17 tok / 0.70 s (23.0 tok/s) |
| Cold, 5,000 lines | 49,225 | 38 | 256.53 s (192 tok/s) | 257.88 s | 21 tok / 1.27 s (15.7 tok/s) |
| Same 5,000 lines, different question | 49,226 | **48,709** | 4.12 s (125 tok/s) | 5.21 s | 17 tok / 1.04 s (15.4 tok/s) |
| Exact repeat, 5,000 lines | 49,225 | **49,221** | 0.128 s | 1.45 s | 21 tok / 1.29 s (15.5 tok/s) |

Observations:

- **Prefix reuse works for changing suffixes.** `llama-server` reused 91.5%,
  96.1%, and 99.0% of prompt tokens for the 500/1,000/5,000-line windows when
  only the question changed (3.15 s / 3.09 s / 5.21 s versus cold 21.44 s /
  50.47 s / 257.88 s). Exact repeats are full hits dominated by decode
  (0.67–1.45 s).
- **Cold 5,000-line prefill is 4.3 minutes.** This cannot be an interactive
  wait; Phial needs background prefill/chunking and context checkpoints.
- **Appending newer lines is much cheaper than a cold rebuild.** A 1,000-line
  prefix took 55.32 s cold; appending 100 newer lines (14,388 prompt tokens)
  reused 12,785 tokens and took 8.19 s (1,603 tokens / 7.44 s prefill).
- **Switching back to a smaller window after 5,000 lines missed the cache.**
  The 500-line repeat after the 5,000-line run cached only 38 tokens and took
  28.19 s; retain multiple slots/checkpoints or accept a rebuild when the
  active window changes.
- **Memory is close to the comfort ceiling at 65,536 context.** Peak RSS was
  ~7.0 GB (runner ~5.8 GB) at 49k-token prompts; KV quantization
  (`-ctk/-ctv q8_0`) and a smaller active budget deserve measurement before
  enabling this by default on a 16 GB fanless Air.

### Qwen3.5-4B MLX 4-bit on `mlx_lm.server`: partial context/cache trial

Artifact: `mlx-community/Qwen3.5-4B-4bit` (`model.safetensors`
3,034,300,695 bytes / 3.03 GB). Engine: mlx-lm 0.32.2 / MLX 0.33.0, prompt
cache 4 sequences / 4 GiB, thinking disabled, same prompts as above.

- Cold 500 lines: 26.05 s; exact repeat 0.905 s (6,084 cached); same transcript
  with a different question: 25.85 s with only 41 cached tokens (full
  re-prefill).
- Cold 1,000 lines: 59.32 s; exact repeat 1.131 s (13,189 cached); same
  transcript with a different question: 59.58 s with only 41 cached tokens.
- The 5,000-line request failed with Metal `Insufficient Memory` after
  ~30.7k prompt tokens while the prompt cache held multiple sequences and
  system swap was already ~4.2 GB. Retry with a smaller prompt cache / KV
  quantization is still required; this is not a demonstrated model limit.
- **Why changing-question reuse failed:** this server splits chat prompts into
  a system segment and a single user segment. The transcript and question were
  in the same user message, so changing the question invalidated that whole
  segment and only the 41-token system segment cached. Phial should keep the
  canonical transcript in a stable segment or use an engine cache API explicitly.

**Artifacts:** temporary model assets, the MLX append prototype, and current
server logs live in `/tmp/halbarad-phial-bench/` (not committed). Legacy
eval corpus/results and old eval harnesses were removed to avoid mixing the
old 1–3/protected scheme with the v2 4-level quality eval.

**Active inference focus:** iterate Phial inference with **Gemma 4 E2B QAT
GGUF / llama.cpp** as the baseline for all future testing. Keep new model
decisions and benchmarks in this plan; `plan/phial-models.md` is semi-retired
reference only. Next work: E2B prompt/context layout and quality evals, raw vs
projected context prompts, TUI frame-time sampling, and targeted comparisons
only when they can change the active leader.

### Gemma 4 / Qwen 3.5 512-line rolling-context harness sweep (2027-01-01)

**Current decision:** use **Gemma 4 E2B QAT GGUF on llama.cpp** as the current
Phial leader and default for future testing. It is the fastest measured
512-line configuration at **9.56 lines/s**, uses the engine's working hybrid
prefix cache (98.6%), and fits the target footprint at 3.35 GB. Gemma 4 E2B
is **>8 lines/s on two independent harnesses** (llama.cpp 9.56; append-only
MLX 8.58), and **Qwen 3.5-2B** is **>5 lines/s** (append-only MLX 5.51). The
progressive sliding-window/cache issue is a stock-MLX `LRUPromptCache`
limitation, not a model or fundamental ceiling: append-only boundary caches
avoid trimming and restore MLX to near-llama.cpp speed while preserving the
512-token sliding-window semantics.

`eval/phial/bench_inference.py --context-lines 512 --ctx 16384 --offset 1000`
with one `NeedsModel` line per request, append-only context, and rollover to
256 lines after overflow:

- **E2B QAT GGUF / llama-server:** 700 lines in 73.2 s = **9.56 lines/s**;
  mean 0.105 s, median 0.097 s, p95 0.128 s; 2 rollovers; parsed 700/700;
  `cache_hit_ratio` **98.58%** (2,200,770/2,232,481 tokens; `cache_n` grew
  with context, e.g. 5,040 at 485 lines with only 28 new tokens).
- **E4B QAT GGUF / llama-server:** 700 lines in 187.6 s = **3.73 lines/s**;
   mean 0.268 s, median 0.228 s, p95 0.347 s; 2 rollovers; parsed 700/700;
  `cache_hit_ratio` **98.58%** (same prompt cache behavior).
- **E2B MLX 4-bit / `mlx_lm.server` 0.32.2:** 450 lines in 943.9 s =
  **0.477 lines/s**; mean 2.098 s, median 2.133 s, p95 4.014 s; 1 rollover;
  parsed 450/450; `cache_hit_ratio` **8.37%**. Small-context probe cached
  ~90% of the prompt, but at 512 lines `mlx_lm.server` cached only 226 tokens
  per call while prompt tokens reached 5,068, so it re-prefilled the whole
  context every request. `mlx_lm.server` is ~20x slower than llama-server E2B
  on the same 512-line input.
  - **Root cause:** Gemma 4's local attention layers use `RotatingKVCache`
    (`sliding_window=512`). Once the ring wraps (`offset >= max_size`),
    `RotatingKVCache.is_trimmable()` returns `False`; `LRUPromptCache` then
    cannot trim the longer assistant/user cache to the new common prefix and
    falls back to the 226-token system cache. Small-context prompts (<512
    tokens) were trimmable and cached normally.
  - **Upstream status:** mlx-lm issue #980 documents this for hybrid models;
    PR #999 added wrapped-rotating-cache trimming but was closed unmerged
    (maintainer backlog) and main still has the `offset < max_size` gate.
    Issue #1494 warns that naive windowed-cache trim can return KV state that
    does not match the keyed prefix.
  - **Append-only MLX prototype (works):** `/tmp/halbarad-phial-bench/bench_mlx_append.py`
    keeps a separate context-boundary prompt cache, deep-copies it for each
    prediction, and advances the saved cache only by appending tokens shared
    with the next prompt (no trim). 450 lines at 512 context: **52.5 s =
    8.58 lines/s**, 450/450 parsed, 1 rollover; 444/450 labels matched the
    stock cold MLX baseline (6 near-tie flips from chunking/numerics).
    This is ~18x faster than stock `mlx_lm.server` and close to llama-server
    E2B while preserving the 512-token sliding-window semantics. The same
    prototype loaded Qwen3.5-4B MLX 4-bit (attention + linear/SSM hybrid) and
    ran a 30-line probe at 2.66 lines/s with 30/30 parsed, confirming the
    snapshot/append pattern is not Gemma-specific.
  - **Append-only 512-line sweep (450 lines each, temperature 0, one rollover):**
    E2B MLX 4-bit: 52.5 s = **8.58 lines/s** (median 0.107 s, p95 0.135 s);
    Qwen3.5-2B MLX 4-bit: 81.6 s = **5.51 lines/s** (median 0.182 s, p95
    0.213 s); Gemma 4 E4B MLX 4-bit: 138.5 s = **3.25 lines/s** (median
    0.268 s, p95 0.359 s); Qwen3.5-4B MLX 4-bit: 180.7 s = **2.49 lines/s**
    (median 0.407 s, p95 0.452 s). All 450/450 parsed. The 512-line rollover
    checkpoint was the max call for each (E2B 2.1 s, Qwen2B 4.3 s, E4B 7.1 s,
    Qwen4B 10.8 s). For comparison, E2B QAT GGUF on llama-server is 9.56
    lines/s and E4B QAT GGUF is 3.73 lines/s.
  - **Quality comparability:** legacy 1–3/protected quality results were
    removed from the active eval path; all candidates need a fresh matched
    v2 4-class evaluation before quality ranking.
  - **Rejected workaround:** expanding `text_config.sliding_window` to 8192
    made stock `mlx_lm.server` cache at 94% (8.18 lines/s) but broke model
    outputs at long context (only 63/450 parsed; cold prompt produced empty
    output); reverted.
  - **Implication:** stock `mlx_lm.server` has no flag that fixes this; an
    MLX sidecar should own append-only cache snapshots (or patch the cache
    contract with correctness tests) rather than rely on `LRUPromptCache`
    trimming wrapped rotating caches.
- **E4B Ollama (MLX runtime):** 500 lines in 184.3 s = **2.71 lines/s**;
  mean 0.369 s, median 0.315 s, p95 0.439 s, first-call load 13.6 s; 1
  rollover; parsed 500/500. `prompt_eval_count` grew to 5,068 while
  `prompt_eval_duration` stayed ~0.09–0.18 s, so prefix caching works, but
  Ollama exposes no cached-token count.
- **12B Ollama (MLX runtime):** 60-line probe = 1.02 lines/s; at 512 lines
  (6,428 prompt tokens) an exact-repeat prompt took 0.55 s, but any changed
  prompt (different target or shifted context) took **62–63 s** prefill
  (~100 tok/s); full 500-line run timed out after 1,200 s. Not viable at the
  512-line window here.

 **Takeaway:** for a 512-line Phial context, llama.cpp is the working harness:
**Gemma 4 E2B QAT GGUF is the current leader** (9.56 lines/s, 98.6% measured
prefix cache), with E4B QAT GGUF as the quality alternative (3.73 lines/s).
E2B MLX 4-bit append-only also reaches 8.58 lines/s, while stock
`mlx_lm.server` 0.32.2 drops to 8.4% cache hit and 0.48 lines/s at 512 lines.
Ollama's E4B MLX runtime is ~27% slower than llama-server E4B with no
cached-token telemetry; 12B is ruled out at this window. Quality rankings are
pending the fresh v2 4-class corpus. Raw JSONs are temporary under
`/tmp/phial-gemma-*-c512*.json`; candidates: `gemma4-e2b-mlx`,
`gemma4-e4b-gguf`, and `gemma4-12b-ollama`.

## Evaluation direction: v2 four-level quality eval

- **Taxonomy:** `1` Important, `2` Normal, `3` Background, `4` Ignorable;
  lower number means higher priority. The old 1–3/protected seed corpus, trial
  tables, and legacy results were removed to avoid mixing schemes.
- **Disposition:** `PhialDisposition` depends only on `LineKind` and
  `is_blank()`: blank/client lines `Exclude`; prompt echo/user input/script
  output `ContextOnly`; non-blank `ServerOutput` `NeedsModel`.
- **Protection:** hard allowlist/protection is not part of the current quality
  eval. It is deferred to future Luau/MUD heuristic annotations (see the
  deferred profile/annotation follow-up above).
- **Current slice:** the reviewed, redacted PK/poison source slice lives at
  `eval/phial/genesis/pk-poison-a-man.mud.jsonl` (plus `.sxs.tsv`); it is
  unlabeled and will seed the new 1–4 eval corpus after redaction review.
- **Harness:** `eval/phial/bench_inference.py` defaults to the redacted slice
  and the current leader **Gemma 4 E2B QAT GGUF / llama.cpp**; its prompt and
  parser use the 1–4 scheme.
- **Smoke (2027-01-01):** 30 lines on `pk-poison-a-man.mud.jsonl` with E2B QAT
  GGUF/llama.cpp: 3.87 s, 7.74 lines/s, 30/30 parsed, outputs observed across
  `1..4` (counts 4/12/13/1 for 1/2/3/4). A 1,000-line validation run on the
  same redacted slice recovered the expected steady state: 98.1 s =
  **10.20 lines/s**, 98.7% cache hit, 4 rollovers, 1000/1000 parsed (mean
  0.098 s, median 0.090 s, p95 0.106 s); no speed regression vs the earlier
  9.56 lines/s baseline.
- **Labeling pilot:** `eval/phial/labeling/pk-poison-pilot-draft.jsonl` holds
  the first 51 sampled cases (every 50th `NeedsModel` line across the slice)
  with draft labels, context, and rubric notes. Provisional edge rules are
  recorded in `mume/phial/README.md` and applied to the pilot: target-health
  prompts → Normal, other prompts → Background, `HP:Wounded` prompt →
  Important, enemy death → Normal, tactical tracks/presence → Normal,
  command/score echoes → Ignorable. Distribution remains Background-skewed
  and needs stratification in the next batch.
- **Stratified 512 draft:** `eval/phial/labeling/pk-poison-eval-512-draft.jsonl`
  holds 512 cases balanced **128 per label**, spanning the full redacted slice
  (292 before venom / 220 after venom) and including the corrected 51-case
  pilot. Labels are rule-assisted drafts layered on the agreed edge rules and
  need audit before locking as gold. High-value patterns were checked to keep
  `1` coverage.
- **Audit pass 1 (2027-01-01):** fixed prompt detection for parenthesized
  prompt markers (`*( ...>`), moved room titles/descriptions/separators and
  `- panic` from Normal to Background, classified `You seek to escape...` as
  Normal, and rebuilt the 512 draft keeping 128 per label. Decisions recorded:
  `HP:Bad/Awful/Dying` plus `Move:Tired/Slow/Weak` prompts are Important;
  `Backstab whom?` is prompt noise → Background; ambient wolf/horse tracks
  remain Background; search feedback remains Background. Applied to the draft
  and rebalanced to 128 per label after replacing duplicate Background rows
  with additional Important cases. Next: finish semantic audit of Normal
  action/state bucket, promote to gold, then run the clean quality
  hill-climbing pass against the E2B leader.
- **Audit pass 2 (2027-01-01):** reviewed Normal `action_other` and
  Background room/room-entity/status rows. Fixed 7 Background→Normal combat/
  hostile cases (wolf-rider arrivals, enemy combat actions/bleeding/joining
  fight, hostile room listing) and 7 Normal→Background ambient/feedback cases
  (bear/grasshopper/finch/dot-in-sky sightings, pack-horse condition,
  already-following feedback); kept ambient crow/grasshopper arrivals as
  Background. Rebalanced to 128 per label. Remaining review: ambient wildlife
  movement/arrival boundary and `A ...` room-presence heuristics.
- **Audit pass 3 (2027-01-01):** checked all Background rows for hostile/combat
  verbs and all Normal rows for background patterns; prompt/target-health/
  tracks/hostile-presence categories are consistent with the recorded rules.
  Only deliberate ambient-wildlife Background movements remain (crow/grasshopper/
  finch); flagged `A garden snake slithers harmlessly here.` as a borderline
  Normal→Background candidate.
- **Audit pass 4 (2027-01-01):** moved `A garden snake slithers harmlessly
  here.` (`24350`) Normal→Background; rebalanced by removing a duplicate exits
  row (`22192`) and adding wolf-rider hostile arrival `21330` as Normal.
  Draft remains 512 cases with 128 per label.
- **Audit pass 5 (2027-01-01):** cross-label residual scans clean: Important
  detections/poison/health prompts reviewed; Normal combat hits/presence/tracks
  intentional; Background only ambient wildlife/scenery residuals. No label
  changes. Noted duplicate density for future selection review: 296 unique
  lines across 512 rows (label1 47 unique, label2 114, label3 114, label4 21).
- **Quick E2B quality test (2027-01-01):** current 512 draft vs
  `gemma4-e2b-gguf` with harness default prompt: 238/512 accuracy (46.5%),
  512/512 parsed, 85.5s; per-label F1: 1=0.54, 2=0.37, 3=0.71, 4=0.20;
  Important-vs-rest 81.8%. Largest confusion: 70 Important→Normal
  (detections), 104 Ignorable→Normal (command echoes), 28 Background→Normal.
- **Prompt hillclimb (2027-01-01):** default prompt updated to
  `eval/phial/prompts/mume-priority-v1.txt` (P9; 94.5% on 512 draft, 92.6%
  holdout). Full iteration table, prompt size, latency/variance measurements,
  residual errors, and next steps are in `plan/phial-hillclimb.md`.
- **Prompt-length sweep (2027-01-02):** P9 expanded 1x–8x with additional
  synthetic rule-consistent examples at L32 context: quality held at
  92.8–95.7% through 8x (6x best 95.7%, 8x 95.5%), so no quality degradation
  was observed in range. Latency cost is roughly linear (10.74→6.14 lines/s,
  first call 1.1→11.2s); 6x/8x require `ctx=16384`. Keep P9 1x as the working
  prompt; extra examples up to 4x look quality-safe but need latency/context
  budgeting. Details in `plan/phial-hillclimb.md`.

## Open questions and risks

- **Backend choice:** llama.cpp is the current baseline sidecar: it has working
  hybrid/SWA prefix-cache reuse for the 512-line Gemma loop (98.6% measured
  cache hit, 9.56 lines/s E2B; 3.73 lines/s E4B), while stock MLX
  `mlx_lm.server` 0.32.2 fails to reuse wrapped rotating caches (0.48 lines/s
  E2B). An append-only MLX cache sidecar restores 8.58 lines/s for E2B and
  supports Qwen hybrids (5.51 lines/s Qwen3.5-2B) but requires owning cache
  state outside the stock server; measure `mistral.rs` before committing.
- **Model quality vs. latency:** the current working decision favors **Gemma 4
  E2B QAT GGUF / llama.cpp** on speed-adjusted throughput (9.56 lines/s at 512
  vs E4B GGUF 3.73). All quality rankings must be redone under the new 1–4
  pure-classification corpus; legacy 1–3/protected numbers are not comparable.
  Do not silently switch models; make the profile explicit.
- **Context value:** how much of the recent window actually helps short
  questions? Compare raw recent lines, annotations/metadata, and rolling
  summaries later.
- **Observer API:** `Transcript` currently supports one observer; adding Phial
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
