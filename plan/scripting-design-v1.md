# Scripting Design v1

**Status:** v1 design accepted; implementation starting
**Last updated:** 2026-12-11
**Implementation:** `crates/halbarad-script` (planned)
**Related:** `plan/scripting-ecosystem-compat.md`,
`plan/scripting-tech-stack.md`, `plan/seams.md`, `plan/backlog.md` B-058/B-059/B-060

## Decision

Halbarad v1 scripting is:

- **Luau** via `mlua`
- **one `ScriptHost` per `MudEngine`**
- **Rust `regex` only** for rule matching
- **declarative retained UI model**
- **no PCRE2**, no LuaJIT, no PUC Lua
- **no package management** in the initial scripting release
- **no portability tests or PUC Lua oracle** in v1
- **no matcher prefilters** in v1; fast follow only if benchmarks justify it

The design goal is a small, native scripting system that is fast, sandboxable,
and pleasant for new Halbarad scripts. Porting other clients’ scripts is a
post-v1 workstream.

## Scope

### v1 includes

- Luau scripting runtime
- per-engine `ScriptHost`
- triggers, aliases, macros, timers
- literal, glob, and Rust `regex` rules
- script-to-engine and engine-to-script events
- declarative UI model
- capability-based host API
- script errors, timings, and hot reload
- local script loading
- benchmark and sandbox tests

### v1 excludes

- PCRE2 or PCRE-compatible regex
- PUC Lua, LuaJIT, or a second Lua runtime
- package management: manifest, dependencies, install/update/remove
- portability tests, fixture verification, or PUC Lua differential tests
- matcher prefilters, `aho-corasick`, `memchr` layer, or multi-pattern engine
- Mudlet/MUSHclient/TinTin runtime emulation
- full Mudlet API parity or Geyser emulation
- WASM plugin hosting
- arbitrary FFI or native extensions
- server-pushed code execution without consent

## Architecture

```mermaid
flowchart LR
  Wire[Telnet / connection] --> Engine[SessionEngine]
  Engine --> Rules[Rule matcher: Rust regex]
  Rules -->|match only| Host[ScriptHost: Luau]
  Host --> Actions[ScriptAction]
  Actions --> Shell[Shell / renderer]
  Host --> UI[UiModel]
  Timer[Scheduler] --> Host
```

Proposed crate: `halbarad-script`.

- `ScriptHost`: owns one Luau runtime per `MudEngine`.
- `RuleSet`: compiled literal/glob/regex rules, aliases, macros, timers.
- `ScriptEvent`: typed input to the runtime.
- `ScriptAction`: typed output from the runtime.
- `ScriptValue`: conversion boundary; no `serde_json::Value` on the hot path.
- `UiModel`: retained widget tree; renderer diffs it.

The existing `MudEngine` event/action port remains the engine boundary. Scripts
emit actions; they do not mutate terminal or connection internals directly.

## Lifetimes and ownership

- One `ScriptHost` per `MudEngine`.
- A reconnect is the same engine and the same script host.
- A new MUD/engine gets a new script host.
- “Session” means a sustained connection, not the engine lifetime.
- Script state and timers survive reconnect.
- Connection-scoped events still fire on connect/disconnect. Scripts that cache
  connection-specific state must reset it explicitly.
- No cross-engine script state in v1.

## Runtime

- **Luau** is the only v1 scripting language.
- `mlua` is the binding layer. Start with `luau`, `vendored`, and `macros`.
- `async` and `send` are open decisions. Default to one runtime per engine; add
  `send` only if the shell/engine threading model requires it.
- Start interpreter-first. Luau JIT is an open performance decision, not a v1
  requirement.
- No PUC Lua, LuaJIT, pure-Rust Lua VM, Rhai, Rune, JS, Python, or WASM in v1.

## Script API

Minimum host surface:

- `send` / `send_bytes`
- `echo` / output
- `trigger` / `alias` / `timer` registration and removal
- `on_line`, `on_prompt`, `on_connect`, `on_disconnect`
- GMCP/MSDP/MSSP event hooks
- `ui` model access
- `store` for script state
- `settings`
- `log`

All host calls are capability-checked. The API names are not final; the
capability boundary is.

## Rules and matching

A rule has:

- id, name, group, priority, enabled
- kind: literal, glob, Rust regex, script predicate, multiline
- pattern, case sensitivity, whole-line flag
- capture metadata
- action: script callback, send text, replace/suppress, or chain
- multiline window/state
- source location and owner

Matching order is deterministic: priority, group order, registration order.

v1 matcher:

- literal rules: direct substring match
- glob rules: `globset` or `wildmatch`
- regex rules: Rust `regex`, compiled once and cached
- no prefilter index
- no `aho-corasick`
- no direct `memchr` layer
- no `regex-automata` multi-pattern engine
- no PCRE2, `fancy-regex`, Oniguruma, or JIT

`regex` already performs internal literal optimization. Add prefilters only if
B-060 benchmarks show the simple matcher is insufficient.

Imported PCRE-only features — lookaround, backrefs, atomic/possessive groups,
conditionals, recursion, `\K`, `\G`, `\R`, `\X`, `\C`, branch reset, duplicate
names, backtracking verbs — are translation diagnostics/manual fixups, not v1
runtime features.

## Aliases and macros

Proposed pipeline:

```text
macro expansion
  -> alias matching
  -> compound splitting
  -> engine/local-command handling
```

The exact order is open because the current shell splits compound input before
engine submission. Define one seam and test it.

Aliases need capture variables, command rewriting, and a loop/recursion guard.

## UI model

- Declarative retained tree.
- Widgets: panel, text, gauge, list, input, overlay.
- Dock slots and main/overlay regions.
- Style tokens, not arbitrary terminal painting.
- Text spans may carry ANSI/SGR for fidelity.
- Scripts mutate the model; renderer diffs and coalesces.
- Scripts cannot block rendering or corrupt scrollback.
- No Geyser runtime. Mudlet/MUSHclient UI translation is post-v1.

## Security

Threat model:

- Local scripts: trusted, but protected from accidental damage.
- Shared packages: untrusted by default.
- Server-installed packages: hostile by default; auto-install is off by default.

Controls:

- capability manifest: `fs.read`, `fs.write`, `net`, `process`, `clipboard`,
  `secrets`, `ui`, `gmcp.send`
- default deny outside the package/profile directory
- no `loadlib`, `package.loadlib`, FFI, or bytecode loading
- password input bypasses script events
- per-callback time/instruction budget
- memory cap
- recursion limit
- timer budget
- process isolation later if capabilities plus limits are insufficient

Luau sandbox/interrupt is the in-process baseline. It is not a substitute for
capability design.

## Persistence and packaging

- v1 supports local script loading only.
- Package management is deferred: B-058.
- No manifest, dependency solver, install/update/remove, or repository policy
  in the initial scripting release.
- Script state persistence is an open design choice. Do not assume a format yet.

## Observability

- Stack traces with source locations.
- Per-script timing.
- Trigger match counters.
- Hot reload with timer/closure/widget cleanup.
- REPL/eval command.
- Script errors are non-fatal to the engine.

## Testing

v1:

- Luau interpreter vs JIT benchmark.
- 200k-line matcher benchmark with literal/glob/regex rules.
- Cross-boundary benchmark for trigger callbacks with captures.
- Sandbox tests: infinite loop, memory growth, filesystem read, process spawn,
  secret read.
- Hot reload tests.
- PTY/UI tests for script-driven UI changes.

Not v1:

- PUC Lua differential tests.
- Fixture-based portability tests.
- Cross-client translation verification.

## Implementation outline

1. Create `halbarad-script` with `ScriptRuntime`, `ScriptHost`, `ScriptEvent`,
   `ScriptAction`, `RuleSet`, and `ScriptValue`.
2. Add Luau via `mlua`; own one host per `MudEngine`; wire connect/disconnect.
3. Implement literal/glob/Rust-regex rules and deterministic ordering.
4. Add trigger/alias/timer host APIs.
5. Add minimal declarative UI model.
6. Add capability checks, limits, and secret isolation.
7. Add benchmarks and sandbox tests.
8. Wire the shell/engine actions end to end.

## Open decisions

- `mlua` `send` vs one `!Send` runtime per engine.
- Luau interpreter vs JIT default.
- Exact script API names and event payloads.
- Event ordering and alias/macro/compound-input pipeline.
- Resource-limit numbers.
- Script-state persistence model.
- Local script discovery/loading path.
- UI schema and widget lifecycle.
- How much of the UI model lands in the first scripting release.

## Future versions

- v2 candidates: package management, porting pipeline, portability tests,
  prefilters, PCRE2 if corpus proves the tail is too large, LuaJIT if Luau
  misses the performance target, WASM isolation/plugins, pure-Rust Lua.
- Keep the `scripting-design-vN` naming so v2 can supersede this document
  cleanly.
