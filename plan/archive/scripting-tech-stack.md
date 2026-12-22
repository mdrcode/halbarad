# Scripting Tech Stack: Runtime, Binding, Sandbox, and Regex Audit

**Status:** archived research; Luau-only, Rust-regex-only v1 adopted in
`plan/archive/scripting-design-v1.md`; portability tests deferred
**Last updated:** 2026-12-12
**Priority:** P0 performance and power; P1 mechanical/AI-assisted portability
**Related:** `plan/archive/scripting-design-v1.md`, `plan/archive/scripting-ecosystem-compat.md`,
`plan/architecture.md`, `plan/backlog.md` B-007/B-038

## Purpose

This is an independent audit of the Rust implementation options for Halbarad
scripting. It deliberately casts wider than the likely answer. The goal is to
know what we are rejecting and why, not to justify Lua after the fact.

Three separate decisions are often conflated:

1. **Script language and runtime**: Lua 5.1, LuaJIT, Luau, Rhai, Rune, Koto,
   JavaScript, Python, WebAssembly, or a custom DSL.
2. **Rust binding layer**: `mlua`, `rlua`, `luau`, `rquickjs`, `pyo3`,
   `wasmtime`, and so on.
3. **Matching engine**: Rust `regex`, `regex-automata`, `aho-corasick`, glob
   matchers, and deferred alternatives such as PCRE2, `fancy-regex`, and
   Hyperscan/Vectorscan.

They have different risk profiles. A fast VM with a poor binding layer is a
poor choice; a Rust `regex` engine without lookaround cannot translate every
Mudlet PCRE trigger; a sandboxed WASM host cannot mechanically run Lua
packages.

**v1 scope decision:** use plain Rust `regex` only. `regex-automata`,
`aho-corasick`, and `memchr` are fast-follow optimization candidates, not v1
dependencies. Do not add PCRE2, `fancy-regex`, Oniguruma, or a PCRE
compatibility layer in v1. Imported patterns either translate to Rust `regex`
or become explicit manual fixups.

## Executive summary

- **Use `mlua` as the Lua binding layer unless the benchmark disproves it.**
  It is the only mature binding that covers PUC Lua 5.1-5.5, LuaJIT, and Luau
  behind one API, with async, `Send`/`Sync`, memory limits, hooks, and Luau
  sandbox/interrupt support. PUC Lua/LuaJIT can be vendored; Luau is
  auto-vendored and requires a C++ toolchain. `rlua` is deprecated.
- **Make Luau the only v1 runtime.** It is fast, sandbox-oriented, gradually
  typed, and close enough to Lua 5.1 that future translation is practical. PUC
  Lua, LuaJIT, and portability tests are deferred out of v1.
- **Porting is translation, not source compatibility, and it is post-v1.** We
  do not need a Mudlet or TinTin++ script to run unchanged. Later, we want a
  deterministic source-to-source pipeline, a versioned mapping table, and a
  small manual-fixup report. v1 does not include fixture verification or
  portability tests.
- **Lua-family source is the pragmatic translation input.** Luau is close to
  Lua 5.1, so Mudlet/MUSHclient Lua can be translated with predictable rules.
  TinTin++ and zMUD need real parsers/transpilers, but their output can still be
  idiomatic Luau. A non-Lua target makes every port a semantic rewrite.
- **Rust-native languages are credible alternatives but fail the porting
  requirement.** Rhai is the most mature and sandbox-friendly, but slower and
  not Lua. Rune has the best power/safety story among Rust-native languages.
  Roto is fast but deliberately limited. Koto, Dyon, Gluon, Starlark, Ketos, and
  Steel are not strong fits.
- **Do not use a custom DSL as the general language.** A surface syntax for
  common rules is fine if it compiles to the same IR or Luau. A second
  general-purpose interpreter is a permanent tax.
- **Matching belongs in Rust, and v1 uses plain Rust `regex`.** Compile rules
  once and cache them. Prefilters, `aho-corasick`, `memchr`, and
  `regex-automata` multi-pattern matching are a fast follow only if benchmarks
  justify them. PCRE2, `fancy-regex`, and Oniguruma are deferred research.
- **Hyperscan/Vectorscan is not a first-choice dependency.** Hyperscan is
  x86-only and has a heavy C++ build; Vectorscan supports ARM but its Rust
  bindings are immature. Revisit only if a huge static rule set proves the need.
- **Pure-Rust Lua VMs are a watchlist, not a default.** `luagee`, `luna`,
  `remedy-lua`, `rilua`, `piccolo`, `lunita`, and `ottavino` are interesting for
  memory safety and hard budgets, but are young and not yet a safe bet for a
  primary runtime.
- **WASM is the right future isolation boundary, not the primary scripting
  language.** Wasmtime gives fuel, memory limits, and a strong sandbox, but it
  does not run Mudlet/MUSHclient Lua source mechanically and adds an ABI layer.

## Method and caveats

- Versions and release dates are from crates.io on 2026-12-10.
- Download counts are context, not quality evidence. A new crate with 200
  downloads may be technically excellent; a popular crate may be stale.
- Performance claims are separated into "official claim", "third-party
  benchmark", and "needs our benchmark". None of the published benchmarks match
  Halbarad's workload.
- "Sandbox" means protection from untrusted code, not just memory safety.
  A safe Rust API around a C VM is not automatically a sandbox.
- P0 is end-to-end line latency, not isolated interpreter speed. A fast VM that
  crosses the Rust boundary once per rule can lose to a slower VM that is called
  only on matches.

## Decision matrix

Qualitative, for orientation only. P0 is performance and power; P1 is
mechanical/AI-assisted translation from existing client scripts.

| Option | P0 speed | P0 power | P1 translation fit | Sandbox | Rust fit | Verdict |
|---|---|---|---|---|---|---|
| Luau + `mlua` | High | High | **Highest** | **High** | High | **Default target** |
| PUC Lua 5.1 + `mlua` | Medium | High | High | Medium | High | Deferred; not v1 |
| LuaJIT + `mlua` | **Highest** | High | High | Low | High | Deferred fallback |
| PUC Lua 5.4 + `mlua` | Medium | High | Medium | Medium | High | Deferred; not v1 |
| Rhai | Low-medium | Medium | None | **High** | **Highest** | Not P0/P1 |
| Rune | Medium | High | None | High | **Highest** | Rust-native alternative |
| Koto | Low-medium | Medium-high | None | Medium | High | Not now |
| Roto | High | Low-medium | None | Medium | High | Not general enough |
| Starlark | Low-medium | Medium | None | High | High | Config only |
| QuickJS / `rquickjs` | High | High | None | Medium | High | Plugin option |
| Boa | Low | High | None | Medium | High | Not now |
| Python / `pyo3` | Medium | High | None | Low | Medium | Not now |
| WASM / Wasmtime | High | High | None | **Highest** | High | Isolation option |
| Custom DSL | High if compiled | Low | None | High | High | Surface syntax only |

## Lua deep dive

### PUC Lua

PUC Lua is deferred research, not v1. It is the reference implementation and the
language Mudlet targets, but v1 does not ship it, test against it, or use it as
a fallback. Lua 5.1 remains useful source-dialect context for future porting:
`setfenv`, `getfenv`, `loadstring`, `unpack`, and the 5.1 standard library are
what many Mudlet scripts assume.

Strengths:

- Exact 5.1 semantics make it a useful differential-testing oracle.
- Tiny, stable, embeddable, well-understood C API.
- Tables, closures, coroutines, metatables: enough power for UI and automation.
- Huge body of existing Lua code and documentation.

Weaknesses:

- Slowest credible interpreter in this comparison.
- C runtime; memory safety depends on the C implementation and bindings.
- Standard library includes `io`, `os`, `package`, and `debug`; must be
  stripped for untrusted code.
- Debug hooks used for instruction budgets add overhead.
- 5.1 has no integer subtype and no native bitwise operators.

Verdict: **deferred**. Do not add it to v1. It may return later as a
differential-testing oracle for portability work, not as a shipped runtime.

### LuaJIT

LuaJIT is a JIT compiler for Lua 5.1 with some 5.2 compatibility. It is the
performance ceiling for Lua-family code on desktop platforms. `mlua` supports it
with the `luajit` and `luajit52` features and can vendor it.

Strengths:

- Usually the fastest Lua execution.
- 5.1 language compatibility.
- Mature, widely deployed, MIT-licensed.

Weaknesses:

- FFI and executable-memory JIT make in-process sandboxing of untrusted code a
  much larger risk. `mlua` marks FFI and debug libraries unsafe for a reason.
- JIT is not available or not appropriate on every platform; WASM is not
  supported.
- LuaJIT is 5.1-era; newer Lua features are absent.
- JIT warmup and trace behavior make latency less predictable than an
  interpreter.

Verdict: **deferred performance fallback**. Use only if Luau misses the
performance target, and only for trusted profiles. Never for shared or
server-installed packages.

### Luau

Luau is a Lua 5.1-derived language from Roblox: fast interpreter, optional JIT
on x64/arm64, gradual types, and a sandbox-oriented standard library. `mlua`
supports Luau, including a `sandbox` mode and interrupt callbacks.

Official claims and documented tradeoffs:

- The interpreter is heavily tuned and can match LuaJIT's interpreter on some
  workloads. The JIT is optional and does not make statistical/tracing
  decisions; it compiles selected functions/modules.
- It removes `io`, `package`, most of `os`, most of `debug`, `loadfile`,
  `dofile`, bytecode loading, and `string.dump`.
- It removes `goto`, 64-bit integers, bitwise operators, `__gc`, and tail calls.
- It supports read-only globals, per-script environments, and VM interrupts for
  runaway scripts.
- It is C++ and not formally proven; the sandbox is engineering, not a proof.

Strengths:

- Best combination of speed, safety, and modern tooling among Lua-family options.
- Gradual types are useful for a large UI/API surface.
- Interrupts are a better runaway-script mechanism than PUC debug hooks.
- Active upstream and a real production user (Roblox).

Weaknesses:

- Not exact Lua 5.1: translated Mudlet scripts will hit missing libraries and
  semantics. `getfenv`/`setfenv` exist but deoptimize and complicate isolation.
- No `__gc`, no tail calls, no integer subtype; some scripts need rewrites.
- C++ build (auto-vendored by `mlua`); optional JIT has platform limits.
- Luau's type system is optional but its API/tooling assumptions differ from
  plain Lua.

Verdict: **default target**. Its 5.1 gaps are translation work, not runtime
blockers. The corpus and fixup rate decide whether that work is acceptable; do
not assume it from the marketing page.

### `mlua`

`mlua` is the mature high-level Lua binding for Rust. It started as an `rlua`
fork and now covers Lua 5.1-5.5, LuaJIT, and Luau.

Relevant capabilities:

- Feature flags for `lua51`, `lua54`, `lua55`, `luajit`, `luajit52`, `luau`,
  `luau-jit`, `vendored`, `async`, `send`, `serde`, and `macros`.
- `luau` auto-vendors Luau from `luau0-src`; building it requires a C++
  compiler. `vendored` only selects `lua-src`/`luajit-src` for PUC Lua/LuaJIT.
- WASM support for Lua 5.1-5.5 and Luau (not LuaJIT or Luau JIT).
- Async/await via Lua coroutines; any executor, including Tokio.
- `Lua: Send + Sync` with the `send` feature, at the cost of stricter bounds.
- `Lua::new_with(StdLib, LuaOptions)` for library selection.
- `set_memory_limit`, hooks, Luau sandbox, Luau interrupt, and one-shot
  interrupts.
- Safe API around the C API; module mode and raw C functions are explicitly
  unsafe.

Important nuance: `mlua`'s "safe" means memory-safe API, not an OS sandbox.
`Lua::new()` loads a safe subset, but `io`, `os`, and `package` are still
powerful. For untrusted scripts, start from `StdLib::NONE` and add only the
libraries the API needs. `StdLib::DEBUG` and `StdLib::FFI` are explicitly marked
unsafe; `JIT` is a trusted-code concern even though it is not marked the same
way.

BlightMud is a useful existence proof: a Rust terminal MUD client uses
`mlua` 0.12 with Lua 5.4, `send`, `vendored`, and `macros`, and ships a real
scripting API on top. This is PUC Lua (C), not Luau. It also uses
`Lua::unsafe_new()` and a permissive trust model; that is a warning about
defaults, not a reason to avoid `mlua`.

Verdict: **use it**. The only credible alternative is the standalone `luau`
crate: a pure-Rust Luau implementation that upstream marks highly experimental,
compatibility-incomplete, and not production-ready. It removes the C++ build
but adds semantic risk.

### `rlua` and older Lua bindings

- `rlua` is deprecated in favor of `mlua`; it is now a thin transitional wrapper.
  Do not start new work on it.
- `lua` (the `rust-lua53` binding) is from 2017 and not a serious candidate.
- `lua-sys`, `lua51-sys`, and `luajit-sys` are raw/old FFI crates. Use `mlua`
  rather than assembling a binding layer from these.
- `luau` (standalone crate) is now a pure-Rust Luau implementation, but
  upstream marks it highly experimental and compatibility-incomplete. `mlua`
  has broader coverage, a production path, and a larger user base. Keep `luau`
  as a fallback if the C++ build becomes unacceptable or `mlua`'s Luau API is
  insufficient.

### Pure-Rust Lua VMs

This is the most interesting long-term safety direction, and the least proven.

| Crate | What it is | Status | Assessment |
|---|---|---|---|
| `piccolo` | Stackless Lua VM in pure Rust, GC arena, sandbox/DoS goals | 0.3.3, 2024, API unstable | Excellent design reference; not production |
| `lunita` | Fork of `piccolo` hardened for untrusted scripts | 0.1.3, 2026 | Watch |
| `ottavino` | `piccolo` fork with extended stdlib | 0.4.0, 2026 | Watch |
| `luagee` | Safe Rust Lua 5.1 + LuaJIT 2.1 extensions, fuel/memory/depth limits | 1.0.1, new | Very interesting sandbox; needs audit/benchmark |
| `luna-core` / `luna-jit` | Pure-Rust Lua 5.1-5.5, optional Cranelift JIT | 4.0.3, new | Watch; JIT bypasses instruction budget unless disabled |
| `remedy-lua` | Safe Rust Lua 5.4 superset, budgets, capability API, typed dialect | 0.4.1, new | Watch; strong security story, young |
| `rilua` | Lua 5.1.1 in Rust, WoW addon target | 0.1.30, new | Niche; not general |
| `slew` | Suspendable Lua with embedder budgets | 0.2.0, new | Research only |

Why not use one now:

- They are young; compatibility, performance, and API stability are unproven.
- Most do not have the full 5.1 library surface Mudlet scripts expect.
- A pure-Rust VM removes C memory-safety risk but does not automatically give
  you a capability sandbox; host APIs still decide what scripts can do.
- We would be betting the scripting layer on a pre-1.0 runtime.

Why keep watching:

- If we later need hard in-process budgets and memory safety, `luagee`,
  `remedy-lua`, or `luna` may be a better default than PUC Lua.
- They are useful as differential-testing oracles for our own runtime behavior.

Verdict: **watchlist**, not default.

## Rust-native and alternative languages

### Rhai

Rhai is the most mature Rust-native embedded scripting language. It has a small
dependency footprint, `no_std`/WASM support, `Send + Sync`, a debugger, modules,
closures, operator overloading, and strong sandbox controls: max operations,
max call stack, max string size, progress tracking, and no panics.

Performance:

- Official claim: 1M iterations in 0.14s on a 2.6 GHz Linux VM with the standard
  AST walker; the optional `grain` bytecode VM is around 1.8-2x faster.
- In `script-bench-rs`'s "sort Rust objects" workload, Rhai was 112.02 ms versus
  15.47 ms for `mlua` Lua 5.5 and 11.82 ms for `mlua` Luau. That is one
  interop-heavy workload, not a general verdict, but it is a warning.

Fit:

- Excellent if the requirement is "safe embedded Rust scripting for simple
  automation."
- Poor if the requirement is "run Mudlet/MUSHclient Lua" or "maximum language
  power." It is not Lua, its ecosystem is small, and its object model is not
  Lua's.

Verdict: **not the primary language**. Keep as a possible DSL/evaluation engine
for simple rules if we ever want a non-Lua surface.

### Rune

Rune is an embeddable dynamic language for Rust with a bytecode VM, structs,
enums, pattern matching, async/await, generators, hot reloading, multithreading,
and host-controlled instruction/memory budgets.

Strengths:

- Best Rust-native power/safety combination in this survey.
- Real language features for larger programs, not just expressions.
- Hot reload and sandboxing are first-class concerns.

Weaknesses:

- No Lua source; P1 translation becomes a full semantic rewrite.
- Smaller ecosystem and user base than Lua.
- API and language are still pre-1.0; performance versus LuaJIT/Luau is not
  established for our workload.

Verdict: **the alternative if porting is dropped**. Not the default while
Mudlet/TinTin translation coverage matters.

### Koto

Koto is a simple, expressive embeddable language with a Rust API. It is pleasant
and actively developed, but it has a small ecosystem, no Lua source, and in the
same `script-bench-rs` workload it was 49.33 ms, about 3x slower than `mlua` Lua
5.5. It is not a P0/P1 winner.

### Roto

Roto is a statically typed, Cranelift-JIT-compiled embedded language from NLnet
Labs, designed for high-performance packet filters. It is fast (12.04 ms in the
same workload, ahead of Lua 5.5) and hot-reloadable.

But it deliberately lacks maps/dictionaries and first-class functions, and its
type system is static. That makes it unsuitable for a general UI/automation
language, regardless of speed. It is a good example of a domain-specific
embedded language, not a candidate.

### Dyon, Gluon, Starlark, Ketos, Steel, Mun

- **Dyon**: game-oriented dynamic language with a small ecosystem; not enough
  evidence or adoption.
- **Gluon**: statically typed functional language; good for configuration and
  safe embedding, wrong ergonomics for imperative UI/event scripting.
- **Starlark**: deterministic Python-like configuration language used by Bazel
  and Buck2; excellent tooling and sandbox story, but designed for build
  configuration, not event-driven UI automation. No Lua translation path.
- **Ketos**: Lisp dialect, last release 2019; stale.
- **Steel**: Scheme dialect, active and interesting, but niche and not a
  translation path.
- **Mun**: AOT-compiled, statically typed, hot-reloadable; not a scripting
  language in the dynamic sense and not a translation path.

## Other language hosts

### JavaScript

- **`rquickjs`**: high-level QuickJS-NG bindings; ES2020, modules, async,
  classes, small C engine, good Rust integration. It is a credible plugin
  language if we want the JS ecosystem. It fails the translation requirement and
  adds a C dependency.
- **`boa_engine`**: pure-Rust JavaScript, experimental, >90% ECMAScript, active.
  Slower in the benchmark (79.99 ms) and not a translation path.
- **`deno_core`**: V8-based, powerful, heavy; wrong dependency size for a MUD
  client and no translation path.

### Python

- **`pyo3`**: mature, huge ecosystem, but GIL, packaging, startup, and sandbox
  problems. It fails P1.
- **`rustpython-vm`**: pure-Rust Python, impressive, but slower and incomplete;
  not a primary runtime.

### Ruby, Tcl, PHP

- **`magnus`**: mature Ruby bindings; Ruby is not a MUD scripting lingua franca.
- **`tcl`**: Tcl is embeddable and mature, but the Rust binding is niche and
  stale; no P1.
- **PHP**: no credible general embedding story for this use case.

### WebAssembly

- **`wasmtime`**: production-grade, Cranelift, fuel, epoch interruption, memory
  limits, WASI, strong security process. The best isolation boundary in this
  survey.
- **`wasmer`**: alternative runtime; also mature, but less compelling for us.
- **`wasmi`**: interpreter, smaller/slower; useful when JIT is unavailable.
- **`extism`**: plugin framework over WASM with PDKs for many languages; good
  for a future plugin ecosystem, not for Lua source compatibility.

WASM's benchmark result (2.71 ms for "sort Rust objects") is not a scripting win:
the guest was Rust compiled to WASM, so it is near-native code with a boundary
crossing. It says nothing about dynamic Lua/JS performance.

Verdict: **future isolation/plugin ABI**, not primary scripting.

## Sandbox and resource control

| Runtime | Library restriction | Memory limit | CPU/instruction limit | Process isolation | Notes |
|---|---|---|---|---|---|
| PUC Lua via `mlua` | `StdLib` selection | `set_memory_limit` | debug hooks | Optional | Hooks add overhead; C runtime |
| LuaJIT via `mlua` | `StdLib` selection | `set_memory_limit` | hooks, JIT caveats | Strongly advised | FFI/JIT unsafe for untrusted |
| Luau via `mlua` | `StdLib` selection + `Lua::sandbox` | host allocator | VM interrupt | Optional | Best in-process story |
| Rhai | engine limits | max sizes | max operations | Optional | Little unsafe, strong controls |
| Rune | host budgets | memory limits | instruction budgets | Optional | Rust-native |
| Wasmtime | WASI/capabilities | memory limits | fuel/epoch | Strong | Best isolation, heavy |
| Pure-Rust Lua | varies | varies | fuel/budgets | Optional | Promising, young |

The practical security rule: **untrusted packages should not run in the same
address space as the client unless the runtime has a credible capability and
resource model.** PUC Lua + `mlua` can be made reasonably safe for trusted local
scripts; Luau is stronger; WASM is strongest. LuaJIT is for trusted code.

## Regex and matching engines

### Engine comparison

| Engine / crate | Syntax and power | Worst-case behavior | JIT | Platform/build | Best role |
|---|---|---|---|---|---|
| `regex` | RE2-like; no lookaround/backrefs | Linear `O(m*n)` | No | Pure Rust, portable | Default safe rules |
| `regex-automata` | Same family; expert DFA/NFA APIs, multi-pattern | Linear | No | Pure Rust | Hot compiled rule sets |
| `regex-lite` | Near-`regex`, less Unicode/optimization | Linear | No | Pure Rust, small | Size-sensitive fallback |
| `fancy-regex` | Lookaround, backrefs, hybrid NFA/backtracking | Can backtrack exponentially | No | Pure Rust | Trusted advanced patterns |
| `pcre2` | Full PCRE2; lookaround, backrefs, Unicode | Backtracking; limits | **Yes** | C, vendored; needs patched wrapper | Cached imported PCRE rules |
| `onig` | Oniguruma; Ruby/TextMate syntax | Backtracking | No | C, bindgen | Oniguruma translation only |
| Hyperscan | Multi-pattern, streaming, no full capture semantics | Linear-ish | Native compile | x86 C++, heavy | Huge static prefilters |
| Vectorscan | Hyperscan fork for ARM/Power | Linear-ish | Native compile | C++, newer bindings | ARM prefilter option |
| `aho-corasick` | Literal multi-pattern | Linear | SIMD | Pure Rust | Literal prefilter |
| `memchr` | Byte search | Linear | SIMD | Pure Rust | Line scanning/first-byte |
| `globset` | Glob sets compiled to regex | Linear | No | Pure Rust | Glob triggers |
| `wildmatch` | Glob matching | Linear | No | Pure Rust | Simple globs |

**v1 uses Rust `regex` plus a simple glob matcher.** `regex-automata`,
`aho-corasick`, and `memchr` are fast-follow optimization candidates. PCRE2,
Oniguruma, Hyperscan/Vectorscan, and `fancy-regex` are deferred research.

### What matters for MUD triggers

MUD triggers are mostly short lines and many rules. The expensive parts are:

1. Running too many regexes per line.
2. Compiling regexes at match time.
3. Creating capture strings for rules that do not need them.
4. Backtracking on pathological user patterns.
5. Crossing into Lua for rules that did not match.
6. Multiline state management and per-line allocation.

The TinTin++ data is the clearest evidence that regex matching, not script
execution, can dominate the profile: libpcre2 was ~40% of instructions in a
200k-line workload. We are not adopting its PCRE2/JIT policy in v1. The lesson
is to keep matching in Rust, index rules, and avoid per-rule script calls.

### Recommended matching stack for v1

**v1: keep it boring.**

- Literal rules: direct substring match.
- Glob rules: `globset` or `wildmatch`.
- Regex rules: Rust `regex`, compiled once and cached.
- No prefilter index, no `aho-corasick`, no direct `memchr` layer, no
  `regex-automata` multi-pattern engine.
- No PCRE2, no `fancy-regex`, no Oniguruma, no JIT, no compatibility layer.

`regex` already does internal literal optimization. We do not need to build a
second indexing layer before measuring the simple design.

**Fast follow, only if benchmarks justify it:**

- first-byte / literal-prefix index
- `aho-corasick` for large literal rule sets
- `memchr`-based line scanning
- `regex-automata` multi-pattern matching
- Hyperscan/Vectorscan

This is tracked as B-060. Do not design it into v1.

**Unsupported PCRE features become porting diagnostics.**

Patterns using lookaround, backrefs, atomic/possessive groups, conditionals,
recursion/subroutines, `\K`, `\G`, `\R`, `\X`, `\C`, branch reset, duplicate
names, or backtracking verbs do not translate to Rust `regex`. The translator
must report them with source locations and a suggested manual rewrite. That is
the v1 contract.

### Compilation policy

```text
rule created
  -> compile once with Rust regex
  -> store compiled matcher + capture metadata
  -> match line
       -> evaluate active rules in deterministic order
       -> captures materialized lazily
       -> script callback only on match
```

Do not compile per line. Do not add a runtime regex compiler. Cache compiled
patterns and invalidate them when a package reloads. Optimize the matching loop
only after the benchmark says it matters.

### Capture and boundary policy

- Pass line bytes/offsets to the matcher; avoid allocating a `String` per rule.
- Materialize captures as Lua strings only when the callback reads them.
- Reuse match buffers and scratch space.
- Keep the rule matcher synchronous and allocation-light; queue script actions.
- If a rule needs a Lua predicate, run it only after cheap Rust predicates pass.
- Give each line a matching budget; skip or defer expensive rules rather than
  blowing the frame deadline.

### Deferred research: PCRE2 (not v1)

**PCRE2 is out of scope for v1.** Do not add the dependency, wrapper, JIT
policy, or compatibility layer. This section is retained only to explain why
and to preserve the future decision context.

The upstream `pcre2` crate is a light wrapper, not a full PCRE2 binding. That is
the central implementation issue.

What it exposes:

- `bytes::Regex` and `RegexBuilder`
- flags: caseless, dotall, extended, multiline, CRLF newline, UCP, UTF
- `jit`, `jit_if_available`, `max_jit_stack_size`
- `find`, `is_match`, `captures`, `captures_iter`, `captures_read`
- capture names, compile error offset, raw PCRE2 error code

What it does not expose:

- `pcre2_set_match_limit`
- `pcre2_set_depth_limit`
- `pcre2_set_heap_limit`
- `pcre2_set_offset_limit`
- `pcre2_set_max_pattern_length`
- `pcre2_set_max_pattern_compiled_length`
- `pcre2_set_parens_nest_limit`
- `pcre2_set_bsr`
- `PCRE2_NO_JIT` per match
- callouts, partial matching, DFA matching, substitution
- compile options such as duplicate names, literal mode, no-auto-capture, or
  never-backslash-C

Consequence: **the upstream crate cannot safely run untrusted PCRE2 patterns**
without a fork or a custom wrapper. The defaults are enormous, and the JIT
bypasses some of the limits that do exist.

#### Version and security

The dependency chain as of 2026-12-10:

- `pcre2` 0.2.11
- `pcre2-sys` 0.2.10
- bundled PCRE2 **10.46**, dated 2025-08-27

PCRE2 10.49, released 2026-09-28, contains a security fix for an out-of-bounds
write in the JIT stack APIs. The advisory explicitly affects applications using
`pcre2_jit_stack_create()` and `pcre2_jit_stack_assign()` with unusually high
JIT stack usage, such as patterns with many capturing groups. The impact can
include arbitrary code execution. The `pcre2` crate's `max_jit_stack_size`
path uses exactly those APIs.

PCRE2 10.48 also contains JIT/UTF and 32-bit conversion fixes. The bundled 10.46
predates them. This is not a theoretical version drift: it is a concrete reason
not to ship the upstream crate unpatched on a security-sensitive path.

Build behavior adds another wrinkle: `pcre2-sys` uses the system PCRE2 found by
`pkg-config` unless `PCRE2_SYS_STATIC=1` is set. That gives version drift across
machines. Any future attempt would need a static, pinned, patched PCRE2 build
for reproducibility. That is not a v1 task.

#### JIT behavior

- JIT compilation is per pattern and costs roughly 2.55 µs versus 0.70 µs for
  plain compilation in the TinTin++ benchmark. It repays after about three
  matches, so cache it and never JIT one-shot patterns.
- JIT code is owned by the compiled pattern and freed with it. Hot reload must
  drop patterns, not just replace Lua functions.
- The default JIT stack is 32 KiB on the machine stack. Complex patterns can
  return `PCRE2_ERROR_JIT_STACKLIMIT`.
- A custom JIT stack is created per `MatchData`, which the crate pools per regex
  and per thread. Many rules with custom 1 MiB stacks can reserve a lot of
  address space. A better wrapper shares one JIT stack per thread and uses it
  sequentially.
- `PCRE2_ERROR_JIT_STACKLIMIT` is surfaced by the crate as a match error with a
  raw code, not as “no match.” That is good, but the caller must not collapse
  `Err` into `None`. The public API also does not expose `PCRE2_NO_JIT`, so it
  cannot retry the same match on the interpreter without a custom wrapper.
- JIT does **not** apply `HEAP_LIMIT`. The depth limit is never returned when JIT
  matching is used, and match-limit semantics differ from the interpreter.
  JIT is therefore a weaker security configuration, not just a faster one.
- JIT is disabled by the build on iOS/tvOS, ARM Android, and ARM musl. `jit(true)`
  fails there; use `jit_if_available()` and a runtime capability check.
- JIT can reject unsupported pattern items, such as `\C` in UTF mode. Use
  `jit_if_available()` so the pattern still compiles and falls back.

#### Match limits and failure modes

PCRE2 defaults are designed to avoid false failures, not to protect a host:

- match limit: 10,000,000 backtracking records
- depth limit: 10,000,000
- heap limit: 20,000,000 KiB (about 20 GiB), and not applied to JIT
- max pattern length: unset
- parentheses nesting: 250

For untrusted patterns, set explicit limits. Starting points to benchmark:

- pattern length: 16–64 KiB
- compiled pattern length: 1 MiB
- parentheses nesting: 64–250
- capture groups: 100–256
- match limit: 100k–1M
- depth limit: 1k–10k
- heap limit: 64 MiB (65,536 KiB)
- per-line match budget and compile timeout

These are policy numbers, not constants. The important part is that they are
configurable per package/trust level and that limit errors are surfaced to the
user, not treated as a non-match.

#### UTF, newlines, and semantics

- `ucp(true)` in the crate implies UTF mode and `PCRE2_MATCH_INVALID_UTF`.
  `utf(true)` alone does not obviously do the same in the source, despite the
  documentation claim. Test invalid byte sequences explicitly if triggers run
  on raw bytes.
- `\C` matches one code unit and is unsupported by JIT in UTF mode. `\K`,
  lookbehind, backrefs, conditionals, recursion, and backtracking verbs are
  PCRE2-only and need corpus tests.
- Default newline is LF. MUD lines may arrive with CRLF; either strip line
  endings before matching or use the CRLF/ANYCRLF option. `$` can match before a
  final newline, so line buffers should be normalized.
- UCP changes `\d`, `\w`, and `\s` to Unicode-aware classes. That is usually
  right for names/chat and wrong for byte-oriented protocol text; choose per
  rule or per profile.
- PCRE2 Unicode tables change between releases. Pin the PCRE2 version if
  matching results must be reproducible.

#### MUD regex feature importance

This is a working hypothesis, not a measured corpus result. The point is to
separate “must have” from “compatibility tail.”

| Tier | Features | Importance | Rust `regex` |
|---|---|---|---|
| Core | literals, anchors, `.`, `* + ?`, classes, groups, alternation, `\d \w \s \b`, case-insensitive, captures, named captures, inline flags | Ubiquitous | Yes |
| Common | non-capturing groups, lazy quantifiers, POSIX classes, Unicode properties, extended mode | Common | Mostly yes |
| Tail | lookahead, lookbehind, backrefs, atomic groups, possessive quantifiers, `\K`, `\G`, `\R`, `\X`, `\C` | Occasional | No |
| Rare | conditionals, recursion/subroutines, branch reset, duplicate names, backtracking verbs | Rare | No |
| Irrelevant | callouts, DFA matching, partial matching, substitution, serialization | Not trigger features | N/A |

The important nuance is **package-level impact**. A package with 100 simple
triggers and one lookahead still fails without PCRE2. Count packages containing
at least one tail feature, not just the percentage of patterns.

My prior: most MUD triggers are core; lookaround/backrefs are a small minority;
recursion/conditionals are almost nonexistent. BlightMud is evidence in that
direction: its trigger and alias API is Rust `regex` only, with no PCRE2
fallback. v1 therefore carries no PCRE2. Corpus data only informs a future
revisit, not the v1 design.

#### If PCRE2 is revisited

Do not design it now. The only acceptable trigger for revisiting is corpus data
showing that the PCRE-only tail is too large or too expensive to rewrite. That
would be a separate ADR with its own security, versioning, and maintenance
plan. It must not leak into the v1 API.

## Benchmark plan

The runtime decision should be made by a harness, not by this document.

### Runtime workloads

1. 200k lines, 10 cached regex triggers, mostly non-matching.
2. 200k lines, 100 cached literal/glob rules.
3. 20k one-shot regex operations.
4. 100k alias matches with captures.
5. 1M Lua table/closure operations.
6. 1M Rust-to-Lua and Lua-to-Rust calls.
7. 1k active timers.
8. GMCP event storm.
9. Hot reload of a package with 100 rules and 1k timers.

### Candidates

- Luau + `mlua`, interpreter
- Luau + `mlua`, JIT
- PUC Lua, LuaJIT, Rhai, Rune, and pure-Rust Lua are deferred out of v1.

The v1 benchmark is about Luau interpreter vs JIT and the Rust matcher, not a
cross-runtime bake-off.

### Metrics

- p50/p99 line latency and throughput.
- Match cost by pattern type: literal, glob, and Rust `regex`.
- Allocations per line and per match.
- RSS and startup time.
- Binary size and build time.
- Cross-boundary calls/s.
- Sandbox overhead: memory limit, hook/interrupt, fuel.

### Acceptance gate

Do not choose a runtime that cannot meet the line-latency target under a
realistic 100-rule profile. The target should be set after the first baseline,
not guessed now. A reasonable starting proposal is p99 under 1 ms per line with
no visible frame drop at 10 lines/s, but the benchmark owns the number.

## Proposed spikes

1. **`spikes/script-runtime`**: one small API (send, echo, trigger, timer)
   implemented against Luau, PUC 5.1, and LuaJIT through `mlua`. Same ported
   script, same measurements.
2. **`spikes/trigger-engine`**: Rust rule matcher with literal/glob/Rust-regex
   rules, 200k-line benchmark, capture laziness. No prefilter layer in v1.
3. **`spikes/sandbox`**: malicious scripts (infinite loop, memory growth,
   filesystem read, process spawn, secret read) against Luau via `mlua`.
   Wasmtime remains a future isolation control.
4. **`spikes/wasm-plugin`**: optional; prove the ABI and boundary cost before
   committing to WASM as a plugin path.
5. **`spikes/pure-rust-lua`**: optional; evaluate `luagee`/`remedy-lua` as a
   future safety backend, not as the first implementation.

Each spike should produce a short report with numbers and a go/no-go
recommendation. The runtime decision should be recorded as an ADR.

## Risks

- **Native build risk**: Luau is C++; `mlua` auto-vendors it via `luau0-src`,
  so building from source needs a C++ compiler and a target matrix. Prebuilt
  binaries remove that requirement for end users, not for maintainers/CI. v1
  deliberately avoids PUC Lua, LuaJIT, PCRE2, Oniguruma, and QuickJS.
- **Sandbox overconfidence**: a safe binding does not make a native VM safe
  against hostile scripts. Library whitelisting and resource limits are
  mandatory.
- **Translation drift**: Luau's 5.1 gaps may force more semantic rewrites than
  the corpus predicts. Track manual-fixup rate, not just "does it run."
- **LuaJIT temptation**: the fastest option is also the hardest to sandbox.
  Do not let a benchmark erase the security model.
- **Rust regex feature gap**: imported lookaround/backref/conditional patterns
  become manual fixups. Track the package-level fixup rate; that is the main
  v1 porting risk.
- **JIT platform variance**: LuaJIT/Luau JIT may be unavailable or restricted.
  Always have an interpreter fallback.
- **Pure-Rust Lua immaturity**: promising crates are pre-1.0 and may change
  semantics or APIs.
- **Benchmark theater**: cross-language benchmarks rarely match MUD workloads.
  Build our own before deciding.

## Decisions for you

These are tech-stack-specific; the ecosystem and porting questions remain in
`plan/archive/scripting-ecosystem-compat.md`.

1. **Is `mlua` acceptable as the core Lua binding?**
   Default: yes, if the spike passes. Alternative: standalone `luau` crate or a
   pure-Rust VM.

2. **Is Luau the only v1 scripting language?**
   Default: yes. PUC Lua, LuaJIT, and portability tests are deferred out of v1.

3. **Is LuaJIT ever allowed for untrusted packages?**
   Default: no. FFI/JIT executable memory is too large a risk.

4. **Is exact Lua 5.1 compatibility in v1?**
   Default: no. It is future source-dialect context for porting, not a v1
   runtime or testing requirement.

5. **Are we willing to carry the Luau C++ build dependency?**
   Default: yes. `mlua`'s `luau` feature auto-vendors Luau, and maintainers/CI
   need a C++ toolchain and target matrix. `vendored` is not used for Luau; it
   only applies to PUC Lua/LuaJIT. v1 does not add PCRE2, Oniguruma, or QuickJS.

6. **Is PCRE2 in v1?**
   Default: no. v1 uses Rust `regex` only. PCRE-only patterns become translation
   diagnostics and manual fixups. PCRE2 is deferred research, not a v1
   compatibility layer.

7. **Do we need Oniguruma compatibility?**
   Default: no. It is out of scope for v1.

8. **Is Hyperscan/Vectorscan worth the complexity?**
   Default: no. It is out of scope for v1.

**Resolved for v1:** no prefilter index, `aho-corasick`, direct `memchr` layer,
or `regex-automata` multi-pattern engine. Start with plain Rust `regex`; add
these only if B-060 benchmarks justify it.

9. **Is WASM a plugin path, an isolation boundary, or both?**
   Default: future isolation/plugin path; not primary scripting.

10. **Do we want a typed scripting surface?**
    Default: yes. Emit untyped Luau first, then add optional type annotations
    where they improve API discoverability and porting confidence.

11. **What is the target platform matrix?**
    Default: macOS/Linux/Windows desktop; WASM optional. This determines whether
    LuaJIT/Luau JIT is usable. It does not affect regex, which is pure Rust.

12. **What is the sandbox requirement for shared packages?**
    Default: capability-gated in-process first; process/WASM isolation if the
    threat model demands it.

## Open questions

- Does Luau interpreter meet the line-latency target, or is Luau JIT needed?
- What is the actual Rust/Luau boundary cost for a trigger callback with 5
  captures?
- Does plain Rust `regex` meet the target, or does B-060 need prefilters?
- How much does `mlua`'s `send` feature cost, and do we need cross-thread Lua?
- How many manual fixups does a future Mudlet port need? This is post-v1.
- Is a WASM plugin ABI worth the complexity before the native API stabilizes?

## Sources

- `mlua` README and docs: <https://github.com/mlua-rs/mlua>,
  <https://docs.rs/mlua/latest/mlua/>
- `rlua` deprecation: <https://github.com/mlua-rs/rlua>
- Lua license: <https://www.lua.org/license.html>
- LuaJIT README: <https://github.com/LuaJIT/LuaJIT>
- Luau compatibility: <https://luau.org/compatibility>
- Luau performance: <https://luau.org/performance>
- Luau sandbox: <https://luau.org/sandbox>
- `piccolo`: <https://github.com/kyren/piccolo>
- `luagee`: <https://docs.rs/luagee/latest/luagee/>
- `luna-core`: <https://docs.rs/luna-core/latest/luna_core/>
- `remedy-lua`: <https://docs.rs/remedy-lua/latest/remedy_lua/>
- `rilua`: <https://docs.rs/rilua/latest/rilua/>
- Rhai: <https://rhai.rs>, <https://github.com/rhaiscript/rhai>
- Rune: <https://github.com/rune-rs/rune>
- Koto: <https://koto.dev>
- Roto: <https://codeberg.org/NLnetLabs/roto>
- Starlark: <https://github.com/facebook/starlark-rust>
- Boa: <https://github.com/boa-dev/boa>
- `rquickjs`: <https://github.com/DelSkayn/rquickjs>
- `deno_core`: <https://github.com/denoland/deno>
- PyO3: <https://github.com/pyo3/pyo3>
- RustPython: <https://github.com/RustPython/RustPython>
- Magnus: <https://github.com/matsadler/magnus>
- Wasmtime: <https://github.com/bytecodealliance/wasmtime>
- Wasmer: <https://github.com/wasmerio/wasmer>
- Extism: <https://github.com/extism/extism>
- `script-bench-rs`: <https://github.com/khvzak/script-bench-rs>
- BlightMud: <https://github.com/Blightmud/Blightmud>
- BlightMud regex model: <https://github.com/Blightmud/Blightmud/blob/dev/src/model/regex.rs>
- BlightMud trigger implementation: <https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/trigger.lua>
- Rust `regex`: <https://github.com/rust-lang/regex>
- `regex-automata`: <https://docs.rs/regex-automata/latest/regex_automata/>
- `fancy-regex`: <https://github.com/fancy-regex/fancy-regex>
- `pcre2`: <https://github.com/BurntSushi/rust-pcre2>
- PCRE2 JIT: <https://www.pcre.org/current/doc/html/pcre2jit.html>
- `onig`: <https://github.com/rust-onig/rust-onig>
- Hyperscan: <https://intel.github.io/hyperscan/dev-reference/>
- Vectorscan: <https://github.com/VectorCamp/vectorscan>
- `aho-corasick`: <https://github.com/BurntSushi/aho-corasick>
- `globset`: <https://github.com/BurntSushi/ripgrep/tree/master/crates/globset>
- TinTin++ PCRE2 JIT issue: <https://github.com/scandum/tintin/issues/287>
