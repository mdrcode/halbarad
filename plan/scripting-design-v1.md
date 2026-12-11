# Scripting Design v1

**Status:** v1 design accepted; implementation started
**Last updated:** 2026-12-11
**Implementation:** `crates/halbarad-script` (initial slice)
**Related:** `plan/scripting-ecosystem-compat.md`,
`plan/scripting-tech-stack.md`, `plan/scripting-semantics-research.md`,
`plan/seams.md`, `plan/backlog.md` B-058/B-059/B-060/B-061

## Decision

Halbarad v1 scripting is:

- **Luau** via `mlua`
- **one `ScriptHost` per `ScriptedEngine`/MUD**
- **one Luau VM per `ScriptHost`** in v1; per-package isolation is deferred
- **two-way engine/script composition**: the host sees all server output and
  returns typed actions, including injected input
- **compound input split by the shell/composer**, not the script host
- **synchronous script callbacks** with tick-driven timers; no `mlua` `send`
  in v1
- **Rust `regex` only** for rule matching
- **no script-driven UI in v1**; scripts use transcript `echo` and engine-owned
  GMCP/status
- **manual script loading** via `/load <path>`; no discovery or watcher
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
- per-MUD `ScriptHost`
- triggers, aliases, timers
- literal, glob, and Rust `regex` rules
- host access to all server output and script-to-engine/engine-to-script actions
- capability-based host API
- script errors, timings, and manual loading
- manual local script loading via `/load <path>`
- benchmark and sandbox tests

### v1 excludes

- PCRE2 or PCRE-compatible regex
- PUC Lua, LuaJIT, or a second Lua runtime
- package management: manifest, dependencies, install/update/remove
- automatic script discovery, filesystem watcher, or startup script directory
- script replacement, hot reload, or unload
- portability tests, fixture verification, or PUC Lua differential tests
- matcher prefilters, `aho-corasick`, `memchr` layer, or multi-pattern engine
- Mudlet/MUSHclient/TinTin runtime emulation
- full Mudlet API parity or Geyser emulation
- script-driven UI model; retained script UI is v2
- WASM plugin hosting
- arbitrary FFI or native extensions
- server-pushed code execution without consent

## Architecture

```mermaid
flowchart LR
  Wire[Telnet / connection] -->|all decoded server events| Host[ScriptHost: Luau]
  Host -->|same event| Engine[SessionEngine]
  Engine -->|engine actions| Host
  Host -->|filtered / augmented ShellActions| Shell[Shell / renderer]
  Host -->|inject input| Engine
  Host -->|send input / GMCP| Shell
  Shell --> Wire
  Timer[Scheduler] --> Host
```

The host has two primary message types:

- **`ScriptEvent`**: the host receives one for every engine event, including
  all decoded server output (lines, prompts, subnegotiations, GMCP, lifecycle),
  user input, and ticks, plus one carrying the engine's typed actions. This
  means it does not have to re-parse GMCP or engine state. Raw Telnet bytes are
  not exposed in v1.
- **`ScriptAction`**: the host returns typed actions to the composition.
  `InjectInput` re-enters the user-input pipeline, `SendInput` sends a final
  line, and `SendGmcp` sends a package message. The host never owns the
  connection or writes terminal internals.

`ScriptedEngine<E>` is the composition type. It owns one `E` and one
`ScriptHost`, and implements `MudEngine`. The engine does not own the host and
the host does not own the engine; the wrapper drives both. That avoids a
reference cycle and keeps the existing `MudEngine` event/action port.

v1 specializes the wrapper to `EngineEvent`/`ShellAction`:

```rust
pub struct ScriptedEngine<E> {
    engine: E,
    host: ScriptHost,
}

impl<E> MudEngine for ScriptedEngine<E>
where
    E: MudEngine<Event = EngineEvent, Action = ShellAction>,
{
    type Event = EngineEvent;
    type Action = ShellAction;

    fn apply(&mut self, event: EngineEvent) -> Vec<ShellAction> {
        // event -> engine -> engine actions -> rewrite -> route
        // ...
    }
}
```

A transport-neutral event vocabulary is future work, not a v1 requirement.

Proposed crate: `halbarad-script`.

- `ScriptHost`: owns one Luau VM per MUD/engine instance in v1; per-package
  isolation is deferred.
- `ScriptUnit`: one loaded file, identified by canonical path; owns its rules
  and timers. `/load` rejects a duplicate canonical path.
- `ScriptedEngine<E>`: owns the engine and host; drives event dispatch, action
  rewriting, and outbound routing.
- `RuleSet`: compiled literal/glob/regex rules, aliases, timers.
- `ScriptEvent`: event vocabulary; server output (raw and plain), input,
  lifecycle, tick.
- `ScriptAction`: action/display vocabulary; inject/send input, suppress or
  replace output, GMCP.
- `OutputId`: stable identity for one server line or prompt, assigned at the
  connection boundary and surviving prompt replacement. Suppression and
  replacement target this id, never text.
- `ScriptValue`: conversion boundary; no `serde_json::Value` on the hot path.

Scripts emit actions; they do not mutate terminal or connection internals
directly.

### Event and action ordering

For each event, `ScriptedEngine` runs:

1. host receives the decoded event;
2. engine applies the event and returns typed actions;
3. host processes the typed engine actions and rewrites display actions;
4. host display actions are appended;
5. outbound actions are drained and routed.

Suppression and replacement are display-only: the engine still processes the
original prompt/secret/GMCP event. A script must not be able to corrupt engine
state by hiding a line. Script `Print`/`Echo` actions append after engine
actions unless they explicitly target an `OutputId`.

`InjectInput` is not the same as `SendInput`:

- `SendInput(text)` is a final outbound line. It bypasses aliases and local
  commands and requires the `send` capability.
- `InjectInput(text)` is treated as one user command: alias expansion,
  local-command policy, then engine. It does not re-enter shell compound
  splitting. It carries an origin and depth so a trigger or alias cannot
  re-enter itself without a guard. Script-origin input is not locally echoed by
  default. Both input actions require the `send` capability.

**Action-routing invariant:** every action batch, from connection events,
ticks, user input, or scripts, goes through one outbound dispatcher.
`ShellAction::SubmitInput` and `SendGmcp` are connection effects, not
display-state effects. The current shell only collects `SubmitInput` in the
user-submit path and `ShellState::apply` ignores it elsewhere; that must be
fixed before scripting is wired, or a trigger reaction will be silently
dropped.

## Lifetimes and ownership

- One `ScriptedEngine` per MUD instance; it owns one `SessionEngine` and one
  `ScriptHost`.
- A reconnect is the same `ScriptedEngine`, engine, and script host.
- A new MUD gets a new `ScriptedEngine` and script host.
- “Session” means a sustained connection, not the engine lifetime.
- Reconnect keeps the same VM; live globals, closures, and timers survive. This
  is not a state migration.
- Process restart is a new VM; no script state crosses.
- Connection-scoped events still fire on connect/disconnect. Scripts that cache
  connection-specific state must reset it explicitly.
- No cross-engine script state in v1.

## Runtime

- **Luau** is the only v1 scripting language.
- `mlua` is the binding layer. Enable `luau` and `macros`.
- `luau` auto-vendors Luau from `luau0-src`. Luau is C++; building it from
  source requires a C++ compiler and the target toolchain. This is a build-time
  dependency, not a runtime service. Prebuilt release binaries remove the
  compiler requirement for end users, not for maintainers or CI.
- Do not enable `vendored` for Luau. `vendored` only selects `lua-src` or
  `luajit-src` for PUC Lua/LuaJIT and pulls unused build dependencies here.
- v1 uses one Luau VM per `ScriptHost`/MUD. Per-package VM isolation is
  deferred.
- v1 callbacks are synchronous and timers are tick-driven. Do not enable
  `mlua`'s `send`; the host stays `!Send` with the current-thread shell. Async
  host APIs are a later addition through a queue/poll seam.
- Start interpreter-first. Luau JIT is an open performance decision, not a v1
  requirement.
- No PUC Lua, LuaJIT, pure-Rust Lua VM, Rhai, Rune, JS, Python, or WASM in v1.

## Script API

Minimum host surface:

- `send` (final outbound line) and `send_bytes` (character-mode capability)
- `inject` (re-enter the user-input pipeline)
- `echo` / output
- `suppress` / `replace` server output by `OutputId`
- `trigger` / `alias` / `timer` registration and removal
- `on_output`, `on_line`, `on_prompt`, `on_connect`, `on_disconnect`
- GMCP/MSDP/MSSP event hooks; GMCP is raw module plus payload string
- `settings`
- `log`

All host calls are capability-checked. The API names are not final; the
capability boundary is.

## Rules and matching

A rule has:

- id, name, group, enabled
- kind: literal, glob, Rust regex
- pattern, case sensitivity, whole-line flag
- capture metadata
- action: script callback, send text, or replace/suppress
- source location and owner

Matching order is registration order. There is no priority, sequence, group
tree, multiline, filter chain, or chain head in v1.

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

## Aliases

Proposed pipeline:

```text
user input
  -> shell/composer compound split
  -> alias matching
  -> engine/local-command handling
  -> outbound
```

Compound splitting belongs to the shell/composer, not the script host.
`InjectInput` is one command and enters at alias matching; `SendInput` skips
the pipeline. The first matching alias wins; there is one pass and no recursive
alias expansion. `InjectInput` does not invoke local commands. Alias expansion
may produce multiple outbound commands as multiple actions; it must not
re-enter the shell splitter.

Aliases need capture variables and command rewriting. Recursive alias expansion
is not supported in v1. There is no separate macro layer; simple text
substitutions use aliases. A future fast path may compile static aliases that
emit only fixed text without invoking Luau (B-062).

## V1 semantics

- All enabled triggers run against the original line in registration order.
  There is no first-match stop, priority, chain, filter, or re-match after a
  display replacement.
- The first matching alias wins; there is one alias pass.
- Captures are 1-based in a `matches` table; the whole line is a separate
  argument. Named captures are deferred.
- Callback actions are queued and applied after the current event. There is no
  nested engine apply.
- `echo`/`Print` is display-only and does not feed triggers. Triggers registered
  during a line start on the next line.
- GMCP is exposed as `module` plus raw JSON payload. There is no parsed GMCP
  table in v1.
- Reconnect keeps the VM and live state. `/load` only adds new units; a
  duplicate canonical path is an error. Process restart starts fresh.

## Script UI

No script-driven UI model in v1. Scripts write to the transcript with `echo`;
the existing GMCP/dock status remains engine-owned. Retained script UI, dock
slots, and Geyser translation are v2 work.

## Security

Threat model:

- Local scripts: trusted, but protected from accidental damage.
- Shared packages: untrusted by default.
- Server-installed packages: hostile by default; auto-install is off by default.

Controls:

- capability manifest: `fs.read`, `fs.write`, `net`, `process`, `clipboard`,
  `secrets`, `gmcp.send`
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

## Failure handling

- Every Lua callback runs under `pcall`.
- On error, log the script, rule, and source location; keep the host and script
  running.
- Actions already emitted by the callback stand. There is no per-callback action
  buffer or rollback.
- No per-script error counters, quarantine, or auto-disable in v1.
- A resource-limit violation is a callback error unless the VM itself is
  unusable; recreate the VM only in that case.

## Persistence and packaging

- v1 loads scripts only through `/load <path>`. There is no discovery,
  watcher, startup directory, or package manager.
- Package management is deferred: B-058.
- No manifest, dependency solver, install/update/remove, or repository policy
  in the initial scripting release.
- Reconnect is in-memory: same VM, no persistence step.
- Process restart uses a new VM and does not migrate script state. There is no
  reload, `store`, or disk persistence in v1.

## Loading

- `/load <path>` is a host-level local command. `ScriptedEngine` dispatches it
  before alias expansion; it never reaches the server. Register it in
  local command help/completion.
- The path is absolute or relative to the process working directory. There is
  no startup directory or watcher.
- The host compiles the file first. On failure it logs the error and leaves
  existing scripts untouched.
- Loading the same canonical path twice is an error. There is no replacement or
  reload.
- `/unload` and a script listing command are not v1.

## Observability

- Stack traces with source locations.
- Per-script timing.
- Trigger match counters.
- REPL/eval command.
- Script errors are non-fatal to the engine.

## Testing

v1:

- Luau interpreter vs JIT benchmark.
- 200k-line matcher benchmark with literal/glob/regex rules.
- Cross-boundary benchmark for trigger callbacks with captures.
- Sandbox tests: infinite loop, memory growth, filesystem read, process spawn,
  secret read.
- Trigger on a server line suppresses/replaces it and emits input that reaches
  the connection.
- All enabled triggers run on one line in registration order.
- The first matching alias wins; recursive alias expansion does not occur.
- Script-injected input passes aliases once and does not invoke local commands.
- Script `echo` does not feed triggers; a trigger registered during a line
  starts on the next line.
- GMCP is delivered as module plus raw payload.
- A Lua callback error is logged and the host continues.
- `/load` compiles and registers a file; loading the same canonical path twice
  is an error.
- A failed `/load` logs the error and leaves existing scripts untouched.
- Reconnect preserves host state; a new engine gets a fresh host.

Not v1:

- PUC Lua differential tests.
- Fixture-based portability tests.
- Cross-client translation verification.

## Implementation outline

1. Create `halbarad-script` with `ScriptedEngine`, `ScriptHost`, `ScriptEvent`,
   `ScriptAction`, `RuleSet`, `OutputId`, and `ScriptValue`.
2. Add Luau via `mlua`; own one host per `ScriptedEngine`; wire all server
   events and connection lifecycle.
3. Centralize outbound action routing in the shell so `SubmitInput`/`SendGmcp`
   from any event path reach the connection.
4. Implement literal/glob/Rust-regex rules and deterministic ordering.
5. Add trigger/alias/timer host APIs.
6. Add `/load <path>`, local command help/completion, and duplicate-path
   rejection.
7. Add capability checks, limits, and secret isolation.
8. Add benchmarks and sandbox tests.
9. Wire the shell/engine actions end to end.

## Open decisions

- Luau interpreter vs JIT default.
- Exact script API names and event payloads.
- Whether scripts receive raw `ConnectionEvent` or a neutral `ServerEvent`.
- Resource-limit numbers; limit violations are callback errors unless the VM is
  unusable.

## Fast follow

- B-061: GMCP `json.decode` for raw payloads.

## Future versions

- v2 candidates: retained script UI, package management, porting pipeline,
  portability tests, prefilters, PCRE2 if corpus proves the tail is too large,
  LuaJIT if Luau misses the performance target, WASM isolation/plugins,
  pure-Rust Lua.
- Keep the `scripting-design-vN` naming so v2 can supersede this document
  cleanly.
