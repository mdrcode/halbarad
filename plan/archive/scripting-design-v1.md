# Scripting Design v1

**Status:** archived; v1 implemented; follow-ups tracked in `plan/backlog.md`
**Last updated:** 2026-12-22
**Implementation:** `crates/halbarad-script`; config script loading in `crates/halbarad-supervisor/src/scripts.rs`
**Related:** `plan/archive/scripting-ecosystem-compat.md`,
`plan/archive/scripting-tech-stack.md`, `plan/archive/scripting-semantics-research.md`,
`plan/archive/session-lifecycle.md`, `plan/archive/shell-tick.md`,
`plan/architecture.md`, `plan/backlog.md` B-058–B-082, B-093, B-095, B-101

## Decision

Halbarad v1 scripting is:

- **Luau** via `mlua`
- **one `ScriptHost` per `ScriptedEngine`/MUD**
- **one Luau VM per `ScriptHost`** in v1; per-package isolation is deferred
- **two-way engine/script composition**: the host sees all server output and
  returns typed actions, including outbound commands
- **compound input split by the shell/composer**, not the script host
- **synchronous script callbacks** with tick-driven timers; no `mlua` `send`
  in v1
- **Rust `regex` only** for rule matching
- **no script-driven UI in v1**; scripts use transcript `echo`, desktop `notify`,
  and engine-owned GMCP/status
- **script lifecycle** via `/scripts` (`load`, `reload`, `reload-all`),
  `/reset`, and `config scripts = [...]` startup/`/config <path>` loading;
  no per-script unload, discovery, or watcher
- **line-local output mutation**: triggers can gag, rewrite, append, and style
  the triggering line; prompt mutations are rejected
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
- small, fixed host API
- script errors and manual lifecycle
- manual local script load/reload/reload-all/reset lifecycle plus config
  `scripts = [...]`
- line-local output mutation (gag, rewrite, append, style spans)
- runtime `notify` action
- benchmark and sandbox tests

### v1 excludes

- PCRE2 or PCRE-compatible regex
- PUC Lua, LuaJIT, or a second Lua runtime
- package management: manifest, dependencies, install/update/remove
- automatic script discovery, filesystem watcher, or startup script directory
- automatic filesystem watching or hot reload; manual lifecycle is implemented
  in `plan/archive/session-lifecycle.md`
- script-origin alias expansion or injection
- stable cross-line output identities beyond line-local mutation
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
  Host -->|same event| Engine[TelnetEngine]
  Engine -->|engine actions| Host
  Host -->|filtered / augmented EngineActions| App[App translation]
  App --> Shell[Shell / renderer]
  App -->|send input / GMCP| Wire
  Timer[Scheduler] --> Host
```

The host has two primary message types:

- **`ScriptEvent`**: the host receives server lines, prompts, decoded GMCP
  module data plus raw payload, GMCP ready/disabled, and ticks. Connection
  lifecycle is exposed separately through `connection.on_connect` /
  `connection.on_disconnect`; raw Telnet bytes remain unexposed.
- **`ScriptAction`**: the host returns typed actions to the composition:
  `Print`, `SendInput`, `SendGmcp`, `Notify`, and `Error`. `SendInput` sends a
  final line, `SendGmcp` sends a module message, and `Notify` requests a
  desktop notification. The host never owns the connection or writes terminal
  internals.

`ScriptedEngine<E>` is the composition type. It owns one `E` and one
`ScriptHost`, and implements `Engine`. The engine does not own the host and
the host does not own the engine; the wrapper drives both. That avoids a
reference cycle and keeps the existing `Engine` event/action port.

The wrapper uses the shared `EngineEvent`/`EngineAction` vocabulary:

```rust
pub struct ScriptedEngine<E> {
    engine: E,
    host: ScriptHost,
}

impl<E: Engine> Engine for ScriptedEngine<E> {
    fn apply(&mut self, event: EngineEvent) -> Vec<EngineAction> {
        // event -> host -> engine -> actions -> route
        // ...
    }
}
```

Crate: `halbarad-script`. Its public API is `ScriptedEngine`; the host,
event, and action types stay internal. Script command dispatch metadata stays
internal; `halbarad-supervisor` owns in-app help and completion names in its `help.rs`.

- `ScriptHost`: owns one Luau VM per MUD/engine instance in v1; owns all
  triggers, aliases, and timers; tracks loaded canonical paths. Per-package
  isolation is deferred.
- `ScriptedEngine<E>`: owns the engine and host; drives event dispatch and
  action routing.
- `ScriptEvent`: server lines, prompts, decoded GMCP module data plus raw
  payload, GMCP ready/disabled, and ticks.
- `ScriptAction`: print/echo, send input, send GMCP, notify, and error.

Scripts emit actions; they do not mutate terminal or connection internals
directly.

### Event and action ordering

For each event, `ScriptedEngine` runs:

1. host receives the decoded event;
2. engine applies the event and returns typed actions;
3. host script actions are appended;
4. outbound actions are drained and routed.

`SendInput(text)` is a final outbound line. It bypasses aliases and local
commands. Script-origin input is not locally echoed by default.

**Action-routing invariant:** every action batch, from connection events,
ticks, user input, or scripts, goes through one app dispatcher.
`EngineAction::SubmitInput` and `SendGmcp` are connection effects, not
display-state effects. The app queues them from every path and flushes them
after the event; `ShellAction` carries presentation effects only.

## Lifetimes and ownership

- One `ScriptedEngine` per app supervisor; it owns one `TelnetEngine` and one
  `ScriptHost`.
- `/connect` is rejected while a connection exists; `/config <path>` works
  while disconnected or connected and replaces the VM.
- `/connect` and `/disconnect` do not replace or clear the VM. Retained
  globals, closures, timers, and scripts survive reconnect and endpoint changes;
  `/reset` clears the VM and `/config <path>` installs a fresh one.
- See [session lifecycle](session-lifecycle.md) for the exact `/connect` vs
  `/config` behavior and the connection/engine/script-host ownership table.
- “Session” means a sustained connection; disconnect/reconnect retains the VM
  but resets connection-scoped state and endpoint context.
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
- Use the Luau interpreter only. JIT was benchmarked and dropped: it showed no
  benefit for matcher or callback-bound work and only ~4% on a synthetic
  compute callback.
- No PUC Lua, LuaJIT, pure-Rust Lua VM, Rhai, Rune, JS, Python, or WASM in v1.

## Script API

v1 host surface:

- `send` (final outbound line)
- `echo` / output
- `notify` (runtime desktop notification)
- `script_banner` (optional load-time one-line summary)
- `send_gmcp`
- `trigger_literal`, `trigger_glob`, `alias`, `alias_literal`, `alias_glob`
- `after`, `every` (tick-driven timers)
- `gmcp` decoded object, `gmcp.receive`, `gmcp.get_raw`, `gmcp.is_ready`,
  `gmcp.on_ready`, `gmcp.register`, `gmcp.unregister`
- `connection.is_connected`, `connection.on_connect`, `connection.on_disconnect`
- Lua globals assigned by scripts are readable as shell variables (B-069)

The API names are implemented; the semantic boundary is stable.

## GMCP

Incoming GMCP is decoded once into a host-owned `gmcp` table:

```lua
gmcp.Char.Vitals.hp
gmcp.Room.Info.name
```

Module paths are split on `.` into nested tables. JSON objects, arrays, strings,
booleans, and numbers map to Luau values. JSON `null` maps to `nil`.

Each module update replaces that module's subtree. Partial updates are not
deep-merged by default.

```lua
gmcp.receive("Char.Vitals", function(data, raw)
    echo(data.hp .. " " .. raw)
end)

gmcp.get_raw("Char.Vitals")
gmcp.register("Room")          -- declarative; safe before or after ready
gmcp.unregister("Room.Chars")  -- removes this script generation's desire
gmcp.on_ready(function() echo("gmcp ready") end)
```

`gmcp.register` and `gmcp.unregister` declare desired modules owned by the
current script generation. The host combines the config baseline and all script
generations and advertises the effective list with one full
`Core.Supports.Set` message whenever it changes; module versions from the
baseline are preserved and script-added modules use version 1. Engine-side
module enablement remains controlled by `/gmcp <module> on|off`.

- `receive`, `on_ready`, `is_ready`, `get_raw`, `register`, and `unregister`
  are reserved top-level keys; scripts should not replace the `gmcp` table
  itself.
- `gmcp.register` / `gmcp.unregister` are declarative and may be called before
  or after ready. `unregister` removes only the current script's desire; a
  baseline or another script can keep the module advertised.
- Script reload replaces its desired modules and sends a full Set only if the
  effective list changed. Failed reload keeps the old generation, subscriptions,
  and advertised list.
- `/scripts reload-all`, connected `/config`, and `/reset` replace the VM and
  advertise the new effective list with one full Set while preserving the live
  connection's GMCP readiness and raw cache.
- `gmcp.is_ready()` reports readiness for the current connection.
- `gmcp.on_ready` runs immediately when GMCP is already ready; otherwise it runs
  on the next ready edge. Readiness is edge-triggered, so duplicate `GmcpReady`
  does not rerun callbacks. There is no `on_unready`; scripts guard callbacks
  with `gmcp.is_ready()`.
- `gmcp.receive` callbacks run in registration order before module triggers.
  GMCP payloads received while not ready are ignored.
- Parse failures leave the previous object intact, preserve the raw payload, and
  call callbacks with `data = nil`.
- Empty payloads clear the module subtree.
- Payloads are limited to 1 MiB and 64 nesting levels.
- `gmcp` object and raw state are cleared before ready callbacks; API functions
  are preserved.
- Callback errors are logged and do not stop later callbacks or triggers.
- No new sandbox capabilities are introduced.

## Connection hooks

Transport lifecycle is exposed separately from GMCP readiness:

```lua
connection.is_connected()
connection.on_connect(function() echo("connected") end)
connection.on_disconnect(function() echo("disconnected") end)
```

- `connection.is_connected()` reports whether the current transport is open.
- `connection.on_connect` fires once on each disconnected -> connected edge,
  after transport success and connection-scoped reset, while GMCP may still be
  unready. If registered while already connected, it runs immediately.
- `connection.on_disconnect` fires once on each connected -> disconnected edge
  for manual `/disconnect` or remote EOF/transport loss, after transport close
  and connection-scoped GMCP reset, so callbacks observe
  `connection.is_connected() == false` and `gmcp.is_ready() == false` with an
  empty GMCP cache.
- Failed `/connect` attempts do not fire either hook; `/quit` does not fire
  `on_disconnect` (a future separate `on_quit` hook would own that edge).
- Callbacks are generation-owned and removed by reload/VM replacement. A fresh
  VM created while connected inherits connected state, so scripts loaded into it
  see `connection.is_connected() == true`; `/reset` clears scripts/globals while
  preserving transport state.
- Hook actions use the normal script action path. Hook errors are reported
  without stopping later callbacks.

## Rules and matching

A rule has:

- id and source
- kind: literal, glob, Rust regex
- pattern
- Lua callback

Matching order is registration order. There is no priority, sequence, group
tree, multiline, filter chain, or chain head in v1.

v1 matcher:

- literal triggers: direct substring match
- literal aliases: prefix match at the start of the input; trailing tokens fill `matches`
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

Pipeline:

```text
user input
  -> shell/composer compound split
  -> script lifecycle commands (/scripts load, reload, reload-all, /reset)
  -> alias matching
  -> engine/local-command handling
  -> outbound
```

Compound splitting belongs to the shell/composer, not the script host.
`SendInput` skips the pipeline. The first matching alias wins; there is one pass
and no recursive alias expansion. An alias invokes a Lua callback with captures
and the whole line; the callback emits final outbound lines through `send` /
`SendInput`, and multiple sends become multiple actions. There is no built-in
text expansion or macro layer. A future Lua-free fast path for fixed-text
aliases is not applicable unless alias expansion semantics are introduced
(B-062).

## V1 semantics

- All enabled triggers run against the original line in registration order.
  There is no first-match stop, priority, chain, filter, or re-match.
- The first matching alias wins; there is one alias pass.
- Captures are 1-based in a `matches` table; the whole line is a separate
  argument. Named captures are deferred.
- Callback actions are queued and applied after the current event. There is no
  nested engine apply.
- `echo`/`Print` is display-only and does not feed triggers. Triggers registered
  during a line start on the next line.
- GMCP is exposed as a decoded `gmcp` object, raw payload access, and
  module callbacks. Module triggers still run on the module name.
- Reconnect keeps the VM, live state, and loaded records. `/scripts load` adds
  scripts; `/scripts reload` replaces one; `/scripts reload-all` rebuilds the
  current set in a fresh VM; `/reset` clears the VM. Process restart starts
  fresh.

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

- ~~capability manifest: `fs.read`, `fs.write`, `net`, `process`, `clipboard`,
  `secrets`, `gmcp.send`~~ Deferred to B-058 package management.
- ~~default deny outside the package/profile directory~~ Deferred to B-058
  package management.
- no `loadlib`, `package.loadlib`, FFI, or bytecode loading
- password input bypasses script events
- per-callback time/instruction budget
- memory cap
- recursion limit: Luau stack exhaustion is a callback error
- timer budget: 1,024 timers, 256 callbacks per tick, 100 ms per tick
- process isolation later if capabilities plus limits are insufficient

Luau sandbox/interrupt is the in-process baseline. It is not a substitute for
capability design, which is deferred with B-058 package management.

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

- v1 loads scripts through `/scripts load <path>` at runtime and config
  `scripts = [...]` at startup or `/config <path>`, and manages them with
  `/scripts reload`, `/scripts reload-all`, `/reset`, and `/scripts`. There is
  no per-script unload, discovery, watcher, automatic startup-directory scan, or
  package manager.
- Package management is deferred: B-058.
- B-058 owns the package manifest and capability model: `fs.read`, `fs.write`,
  `net`, `process`, `clipboard`, `secrets`, `gmcp.send`, default-deny
  permissions, and package trust/signature policy.
- No manifest, dependency solver, install/update/remove, or repository policy
  in the initial scripting release.
- Connect/disconnect reuse the current VM and preserve scripts/globals/timers;
  `/reset` clears the VM and `/config <path>` installs a fresh one. There is no
  persistence step across process restart.
- Process restart uses a new VM and does not migrate script state. There is no
  automatic reload, `store`, or disk persistence in v1.

## Loading

- `/scripts ...` is a host-level local command family. `ScriptedEngine` dispatches
  it before alias matching; it never reaches the server. The subcommands are
  `load <path>`, `reload <path>`, `reload-all`, and bare listing. `/reset` and
   `/config` are app-level commands. Register them in local command
   help/completion.
- `/globals ...` is a host-level local command family in `ScriptedEngine`:
  `list` (sorted script-defined names on one line, excluding standard and host
  globals), `show <name>` (pretty JSON up to 20 lines plus total line and JSON
  byte-size status), and `export <name> <path>` (full pretty JSON with trailing
   newline, path relative to process cwd). Missing globals error; values have no
   secret redaction. Tables serialize as JSON arrays/objects; cycles, excessive
   depth, and non-JSON values use placeholder strings. Serialization is capped
   at 10,000 values and 2 MiB of string data: `show` emits `"<truncated>"` and
   reports the budget, while `export` errors and refuses to write. Export also
   refuses to overwrite an existing file. Overwriting standard or host API
   globals is unsupported and undefined behavior.
- `/scripts load` paths are absolute or relative to the process working
  directory. Config `scripts = [...]` paths resolve relative to the config file
  and load on startup or `/config <path>`; use `/scripts reload` to replace an
  already-loaded script.
- The host compiles the file first. On failure it logs the error and leaves
  existing scripts untouched.
- Loading the same canonical path twice is an error; use `/scripts reload` to
  replace.
- `/scripts` lists loaded scripts and registration counts. There is no
  per-script unload.
- `/scripts reload` compiles and executes the new generation before removing the
  old one; a failed reload leaves the old script active.
- `/scripts reload-all` snapshots the loaded paths in load order, replaces the
  VM, and reloads them in order; per-script failures become notices.
- `/reset` replaces the VM with an empty one without changing the connection,
  shell config, history, or loaded config path.
- Config-script load-time `send` actions are ignored with a notice; runtime
  `/scripts load`/`reload` actions forward normally.
- A script may call `script_banner("...")` while loading. Successful lifecycle
  notices render as `Loaded: <path> [banner]`, `Reloaded: <path> [banner]`, or
  `Reset: script VM cleared`. Banners are single-line, trimmed, and optional.

## Observability (deferred)

Per-script timing, trigger match counters, and REPL/eval are deferred out of v1
to B-064. Stack traces with source locations and non-fatal script errors remain
part of v1 failure handling.

## Testing

v1:

- Luau interpreter benchmark. JIT comparison completed; JIT dropped.
- 200k-line matcher benchmark with literal/glob/regex rules.
- Cross-boundary benchmark for trigger callbacks with captures.
- Sandbox tests: infinite loop, memory growth, filesystem/process/network
  access, secret read, and dangerous base globals.
- Trigger on a server line emits input that reaches the connection.
- All enabled triggers run on one line in registration order.
- The first matching alias wins; recursive alias expansion does not occur.
- `SendInput` bypasses aliases.
- Script `echo` does not feed triggers; a trigger registered during a line
  starts on the next line.
- GMCP is delivered as a decoded object, raw payload, and module callbacks.
- `gmcp.register` / `gmcp.unregister` update generation-owned desires and send
  one full `Core.Supports.Set` when the effective list changes, including when
  `gmcp.on_ready` runs immediately during `/scripts load`.
- A Lua callback error is logged and the host continues.
- Connection hooks fire once per transport edge, preserve generation ownership,
  reset GMCP state before `on_disconnect`, and run immediately for scripts loaded
  while connected.
- `/scripts load` compiles and registers a file; loading the same canonical path
  twice is an error.
- `/scripts reload` replaces a loaded script; compile/execution failure leaves
  the old script active.
- `/scripts reload-all` rebuilds the current loaded set in original order and
  includes ad-hoc scripts.
- `/reset` clears all scripts and Lua state without disconnecting.
- `/scripts` reports loaded paths and registration counts.
- `/globals list` lists script-defined names on one row; `show` pretty-prints
  JSON with truncation and size status; `export` writes JSON to a file.
- Failed load/reload logs the error and leaves existing scripts untouched.
- Reconnect preserves host state; a new engine gets a fresh host.

Not v1:

- PUC Lua differential tests.
- Fixture-based portability tests.
- Cross-client translation verification.

## Implementation outline

1. Create `halbarad-script` with `ScriptedEngine`, `ScriptHost`, `ScriptEvent`,
   and `ScriptAction`.
2. Add Luau via `mlua`; own one host per `ScriptedEngine`; wire lines, prompts,
   GMCP, and ticks.
3. Queue `SubmitInput`/`SendGmcp` from every event path and flush after the
   event.
4. Implement literal/glob/Rust-regex rules and deterministic ordering.
5. Add trigger/alias/timer host APIs.
6. Add `/scripts` (`load`, `reload`, `reload-all`), `/reset`, connected
   `/config`, local command help/completion, and duplicate-path rejection.
7. Add limits and secret isolation. Done; capability checks are deferred to
   B-058.
8. Add benchmarks and sandbox tests.
9. Wire the shell/engine actions end to end.

## Open follow-ups

Resolved for v1: API names and event payloads are implemented; scripts receive
the neutral `ScriptEvent` view rather than raw `ConnectionEvent`; resource
limits are implemented in `host.rs` (64 MiB memory, 100 ms callback, 1 s load,
1024 timers, 256 callbacks per tick, 100 ms timer tick budget) and remain
tunable; limit violations are callback errors unless the VM is unusable.

Remaining follow-ups tracked in `plan/backlog.md`: B-058 package
management/capabilities (deferred), B-060 matcher prefilters (deferred), B-062
alias-expansion premise (deferred; premise absent), B-064 scripting
observability (deferred), and B-068 reload/reset teardown hook (deferred until
B-058). Completed scripting work:
B-063/B-065/B-066/B-067/B-081/B-082/B-093/B-095/B-101 (B-066 closed obsolete);
B-059 portability/PUC Lua is abandoned.
Output-mutation limits remain unscheduled; see
`plan/archive/scripting-output-mutation.md`.

## Fast follow

- Generic `json.decode` / `json.encode` for non-GMCP data remains separate from
  the decoded `gmcp` object.

## Future versions

- v2 candidates: retained script UI, package management, porting pipeline,
  portability tests, prefilters, PCRE2 if corpus proves the tail is too large,
  LuaJIT if Luau misses the performance target, WASM isolation/plugins,
  pure-Rust Lua.
- Keep the `scripting-design-vN` naming so v2 can supersede this document
  cleanly.
