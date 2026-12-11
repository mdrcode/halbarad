# Scripting: Ecosystem Landscape and Porting Strategy

**Status:** research draft; Luau-only, Rust-regex-only v1 proposed; script UI,
porting, package management, and portability tests deferred
**Last updated:** 2026-12-11
**Priority:** P0 language performance and power; P1 mechanical/AI-assisted
portability
**Related:** `plan/scripting-tech-stack.md`, `plan/seams.md`,
`plan/backlog.md` B-007/B-037/B-038, `crates/halbarad-engine`,
`crates/halbarad-shell`, `crates/halbarad-renderer`

## Purpose

Halbarad needs a scripting system that can customize the engine (and later the
UI), define aliases, macros, triggers, timers, and automation, and eventually
support AI/ML-driven behavior. This document is landscape research, not a final
design.
It answers three questions:

1. What do established MUD clients actually expose to script authors?
2. Which implementation choices preserve performance and power first, and make
   mechanical/AI-assisted porting reliable second?
3. What must be prototyped and decided before committing to a language or API?

The short version: **do not invent a new general-purpose language.** Use a
Lua-family execution substrate, keep matching and hot-path policy in Rust, and
eventually build a **translation pipeline** for scripts from other clients.
v1 ships native scripting only; portability tests and verification are
deferred. We are not aiming for drop-in source compatibility. We are aiming for
a port that is straightforward, reviewable, and repeatable for a human or an AI
assistant.

This changes the portability target:

- **Not required:** a Mudlet or TinTin++ script runs unchanged.
- **Required:** a Mudlet or TinTin++ script can be parsed, translated to
  idiomatic Halbarad code, checked against a mapping spec, and verified with a
  small number of predictable fixups.
- **Not required:** emulating every source-client API at runtime.
- **Required:** a stable target API, deterministic translation tools, and a
  clear report of what could not be translated.

## Evaluation criteria

| Criterion | Why it matters | Evidence to collect |
|---|---|---|
| Script throughput | Trigger-heavy sessions run thousands of matches per second | p50/p99 callback latency, lines/s, instructions, allocations |
| Trigger matching | TinTin++ profiling shows regex dominates the profile | match cost by pattern type, Rust regex vs literal/glob, cached patterns |
| Cross-boundary cost | Script/Rust calls can erase interpreter gains | calls/s, per-call overhead, allocation per call |
| Language power | UI, state machines, async work, data transforms | closures, tables, coroutines, modules, error handling |
| Portability | Existing scripts are the ecosystem | Translation coverage, AST/API/event/regex/UI mappings, manual-fixup rate |
| Safety | Shared packages and server-installed packages are hostile input | capability coverage, sandbox escape surface, resource limits |
| Operability | Users must debug and reload scripts | stack traces, REPL, hot reload, per-script timing |
| Build cost | Native runtimes complicate cross-compilation; Luau is C++ | C++ toolchain, target matrix, prebuilt binaries, binary size |

P0 is not "the interpreter is fast in a microbenchmark." It is **end-to-end
line latency under a realistic rule set**, including matching, capture
creation, script dispatch, action handling, and rendering.

## Landscape

### Summary

| Client | Scripting | Runtime / language | Extension unit | Regex | UI model | Translation difficulty |
|---|---|---|---|---|---|---|
| Mudlet | Lua 5.1 | Per-profile Lua interpreter | Package/module, XML + ZIP | PCRE via lrexlib; Lua patterns | Imperative miniconsoles, labels, Geyser | Medium: logic high, UI medium |
| BlightMud | Lua 5.4 | Rust + `mlua` (Lua 5.4) | Git plugin, `main.lua` | Rust `regex` | Terminal tabs/status/TTS | Low-medium: Lua close, regex close, plugin simple |
| MUSHclient | Lua recommended; many languages | Lua DLL, VBScript, JScript, PerlScript, Python, Tcl, PHP | World/plugin XML + script files | Client regex + scripting regex | Miniwindows, notepad, status line | Medium: Lua API high, Windows/COM low |
| TinTin++ | Custom command language | Native interpreter | Command files | PCRE2 | Terminal text transforms | Medium-hard: parser/transpiler |
| zMUD / CMUD | zScript | Native interpreter, later Lua/WSH | Character/session files | zScript patterns | Windows GUI | Hard: parse modes, legacy semantics |
| KildClient | Perl | Embedded Perl | Perl scripts | Perl regex | GTK UI | Low priority: language mismatch |
| TinyFugue | tf language | Native interpreter | `.tf` files | tf patterns | Terminal | Low priority: language mismatch |
| Lyntin | Python | Embedded Python | Python plugins | Python regex | Terminal/plugin UI | Low priority: language mismatch |

The ecosystem has three useful families: **Lua clients** with large imperative
APIs, **legacy clients** with bespoke command languages, and **modern Rust/Lua
clients** such as BlightMud that choose a small Lua API plus Rust-native regex.
That split drives the porting strategy.

### Mudlet

Sources: [Mudlet Advanced Lua](https://wiki.mudlet.org/w/Manual:Advanced_Lua),
[Mudlet Lua Functions](https://wiki.mudlet.org/w/Manual:Lua_Functions),
[Mudlet Event Engine](https://wiki.mudlet.org/w/Manual:Event_Engine),
[Mudlet Package Manager](https://wiki.mudlet.org/w/Manual:Package_Manager),
[Geyser](https://wiki.mudlet.org/w/Manual:Geyser).

- **Lua 5.1**, per profile. This is the strongest single translation fact in
  the landscape: the source is close enough to Luau that an AST translator can
  handle most of it. Mudlet scripts can use 5.1-era features such as `setfenv`,
  `getfenv`, `loadstring`, and `unpack`; those become explicit translation
  cases, not runtime requirements.
- Several hundred API functions across triggers, aliases, timers, events,
  miniconsoles, labels, gauges, mapper, networking, GMCP, and persistence.
- Regex is available through **lrexlib**, bound as `rex` and backed by PCRE;
  Lua's own patterns are also available. Trigger conditions are commonly PCRE.
  For v1, the translator targets Rust `regex`; patterns using PCRE-only
  features become diagnostics and manual fixups, not a runtime compatibility
  layer.
- Events include `sysDataSendRequest`, `sysConnectionEvent`, GMCP events, and
  custom events via `raiseEvent`. `sysDataSendRequest` can deny a send, so the
  event model is not read-only.
- UI is imperative: `createMiniConsole`, `createLabel`, `echo`, `cecho`,
  `moveCursor`, `selectString`, `replace`, plus the Geyser OOP layer.
- Packages are ZIP archives containing XML and resources, commonly
  `.mpackage`; modules are similar but synchronized back to their source.
  Mudlet can also auto-install packages from a game server via ATCP/GMCP.
- No LuaJIT. This matters for the source dialect, not for our runtime. We do
  not need to execute Mudlet's Lua 5.1 exactly; we need to translate it
  reliably.

**Porting read:** high for trigger/alias/timer logic and most Lua code; medium
for UI packages because Geyser and miniconsole semantics are large and
imperative. The target is idiomatic Halbarad code plus a translation report,
not a Mudlet emulation layer. Server-auto-install is a security requirement,
not a convenience.

### BlightMud

Sources: [BlightMud README](https://github.com/Blightmud/Blightmud),
[BlightMud Lua API types](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/types/blightmud.d.lua),
[BlightMud trigger implementation](https://github.com/Blightmud/Blightmud/blob/dev/resources/lua/trigger.lua),
[BlightMud regex model](https://github.com/Blightmud/Blightmud/blob/dev/src/model/regex.rs),
[BlightMud plugin loader](https://github.com/Blightmud/Blightmud/blob/dev/src/lua/plugin/functions.rs).

BlightMud is the closest architectural peer in this survey: a Rust terminal
MUD client with Lua scripting, GMCP, and a small plugin ecosystem.

- Rust, GPL-3.0, macOS/Linux native, Windows via WSL. Active as of 2026.
  Treat it as a design reference, not a code source, unless the licenses are
  compatible.
- **Lua 5.4** via `mlua` 0.12 with `send`, `vendored`, and `macros`. This is PUC
  Lua (C), not Luau.
- Uses `unsafe { Lua::unsafe_new() }`: full Lua standard library, no sandbox.
  Scripts also get `core.exec` (shell execution), filesystem, sockets, and
  plugin git access. The trust model is “scripts are trusted.”
- Scripting surface: `mud`, `blight`, `regex`, `trigger`, `alias`, `timer`,
  `store`, `settings`, `plugin`, `core`, `fs`, `socket`, `servers`, `prompt`,
  `prompt_mask`, `tts`, `audio`, and optional spellcheck.
- **Regex is Rust `regex`, not PCRE.** `regex.new(pattern, options)` supports
  case-insensitive, multiline, dot-all, swap-greed, and extended mode, plus
  `test`, `match`, `match_all`, and `replace`. No lookaround or backrefs.
- Triggers and aliases are implemented in Lua (`resources/lua/trigger.lua`,
  `resources/lua/alias.lua`), not in the Rust matcher. Every output/input line
  runs Lua listeners; trigger groups iterate their rules and call the Rust
  regex engine per rule. Callbacks have a 2-second `debug.sethook` timeout.
- Plugins are Git repositories cloned into the data directory, with a
  `main.lua` entry point and an auto-load list. There is no manifest,
  dependency solver, or capability declaration.
- Protocol: `libmudtelnet` (Rust), TLS via `rustls`, GMCP, MSDP, MCCP2, MSSP,
  NAWS, TTYPE, and CHARSET.
- UI: `termion`, tabs, top rows, status lines, split view, search, completion,
  screen-reader mode, optional TTS, and audio.
- Persistence: RON files for settings and key-value storage; separate session
  and disk stores.
- Other notable crates: `flate2`, `vte`, `strip-ansi-escapes`, `syntect`,
  `pulldown-cmark`, `serde`, `git2`, `reqwest`, `mio`, `socket2`,
  `encoding_rs`, `unicode-width`, `hunspell`, `rodio`, `tts`, and
  `notify-debouncer-mini`.

**Porting read:** low-medium. The Lua dialect is close, the regex dialect is
Rust `regex` (so patterns are likely easier to translate than PCRE), and the
plugin format is simple. The mismatch is Lua 5.4 versus our proposed Luau
target, plus a permissive security model we should not copy. The important
lesson is architectural: **a modern Rust MUD client ships with Rust regex for
triggers and aliases.** That directly supports the v1 decision to use Rust
`regex` only and treat PCRE-only patterns as translation fixups.

### MUSHclient

Sources: [MUSHclient scripting introduction](http://mushclient.com/scripting),
[MUSHclient features](https://www.gammon.com.au/mushclient/doc/general/features.html),
[MUSHclient functions](http://www.gammon.com.au/mushclient/functions.htm).

- Windows C++ client, historically 32-bit.
- Scripting languages include Lua, VBScript, JScript, PerlScript, Python, Tcl,
  and PHP; Lua is recommended and shipped with the client.
- World and plugin configuration is XML; scripts can live in the world, a
  plugin, a script file, or inline in triggers/aliases/timers.
- The Lua API is large and callback-oriented: `Note`, `ColourNote`, `Send`,
  `GetVariable`, `SetVariable`, trigger/alias/timer management, and plugin
  lifecycle callbacks such as connect/disconnect.
- Miniwindows and notepad provide UI; much of the surface is Windows-specific.
- Wildcards and regex are both first-class; scripts often receive
  `(name, line, wildcards)`.
- For v1, MUSHclient regex patterns translate to Rust `regex`; PCRE-only
  features become diagnostics and manual fixups.

**Porting read:** high for pure Lua logic and a useful subset of the API;
medium for plugin callbacks; low for COM, Windows UI, and other language
engines. A MUSHclient translation profile is worthwhile if its Lua packages are
in scope, but it should not drive the core language choice.

### TinTin++

Sources: [TinTin++ manual: PCRE](https://tintin.mudhalla.net/manual/pcre.php),
[TinTin++ PCRE2 JIT issue #287](https://github.com/scandum/tintin/issues/287),
[TinTin++ changes](https://tintin.mudhalla.net/news.php).

- Custom `#` command language, not Lua. Aliases, actions/triggers, gags,
  highlights, substitutions, variables, functions, loops, events, classes.
- PCRE2 for regex; `%1`-`%99` captures; `@var` variables; command files.
- A 200k-line callgrind workload attributed **~40% of instructions to
  libpcre2** and another ~6% to TinTin's regex wrapper. Enabling PCRE2 JIT only
  for cached patterns produced **~31% faster** trigger-heavy sessions; enabling
  it for one-shot `#regexp`/`#replace` made those **~34% slower**.
- That is the single most important performance lesson in this survey:
  **the trigger engine, not the scripting VM, is the first bottleneck.** v1 does
  not adopt PCRE2 or its JIT policy; TinTin patterns translate to Rust `regex`
  or become manual fixups.

**Porting read:** medium-hard. There is no Lua source to translate; a parser and
transpiler are required. The command language is compact, but its evaluation
model, captures, classes, and aliases are not Lua. A source-to-IR translator is
a real project, not a regex rewrite. The output should be native Halbarad code,
not a TinTin interpreter embedded in the client.

### zMUD / CMUD

- zScript is a bespoke command language with multiple parsing modes
  (verbatim, parse, script, trigger), `@var`/`%var`, expansion/evaluation, and
  `#` commands.
- Legacy Windows clients; CMUD added some Lua/WSH support, but the ecosystem is
  dominated by zScript.
- Semantics are tightly coupled to the client's parser and GUI.

**Porting read:** hard. Only a subset of simple triggers/aliases/variables is
mechanically translatable. Treat zScript as a later translation target, not a
launch requirement.

### KildClient, TinyFugue, Lyntin

- KildClient embeds Perl and uses GTK; scripts are Perl, not Lua.
- TinyFugue uses its own `tf` language and terminal model.
- Lyntin uses Python plugins.

These are useful evidence that MUD scripting has no single language, but they
are poor first porting targets. Supporting them would mean embedding additional
runtimes or writing additional translators, which conflicts with P0 simplicity.

## Runtime options

### Comparison

| Option | Performance | Power | Source familiarity | Sandbox | Rust integration | Verdict |
|---|---|---|---|---|---|---|
| PUC Lua 5.1 via `mlua` | Baseline Lua | High: tables, closures, coroutines | Exact Lua 5.1 | Good with restricted libs | Strong | Deferred research; not v1 |
| LuaJIT via `mlua` | Highest interpreter/JIT | High, plus FFI | Lua 5.1 plus extensions | Weak if FFI/bytecode exposed | Strong | Deferred performance fallback |
| PUC Lua 5.4 via `mlua` | Faster than 5.1 | High | 5.1-ish, with breaks | Good | Strong | Not v1 |
| Luau via `mlua` | Fast interpreter; optional JIT | High; gradual types | 5.1-derived; close enough to translate | Designed for sandboxing | Strong | **Default target** |
| Rhai | AST interpreter, slower | Medium; small stdlib | None | Good | Native Rust | Not P0/P1 |
| WASM plugin host | Varies by guest | Very high if multi-language | None for Lua source | Strong | Strong | Isolation only |
| QuickJS / V8 | Fast JS | High | None | Varies | Workable | Not now |
| Python via PyO3 | Fast enough | High | None | Weak in-process | Workable | Not now |
| Custom DSL | Fast if compiled | Low unless it grows into Lua | None | Good | Native | Surface syntax only |

### What the options mean

**PUC Lua** is out of v1. It may be useful later as a differential-testing
oracle for portability work, but v1 does not ship it, test against it, or use it
as a fallback. Keeping it out avoids a second runtime and a second semantic
contract before the native scripting API is stable.

**LuaJIT** is a deferred performance fallback. It is 5.1-compatible and very
fast, but its FFI and executable-memory model make in-process sandboxing of
untrusted packages a much larger risk. Use it only if Luau fails the
performance target and only for trusted profiles.

**Luau** is the default target. It is based on Lua 5.1, has a highly tuned
interpreter, optional JIT on x64/arm64, gradual types, and a sandbox-oriented
standard library. Its compatibility page is explicit about what is missing:
`io`, `os`, `package`, `debug`, `loadfile`, `dofile`, bytecode loading, `goto`,
64-bit integers, bitwise operators, and tail calls. Those are **translation
cases**, not runtime blockers: the translator can rewrite, replace with
Halbarad APIs, or report a small number of manual fixups.

**Rhai** is a pleasant Rust-native language, but it is an AST interpreter with a
small standard library and no Lua ecosystem. It is not the right bet when P0 is
performance/power and P1 is porting from Lua/TinTin.

**A custom DSL** is tempting for aliases and triggers. Do not make it the
general language. A compact surface syntax for common rules is fine if it
compiles to the same rule IR or Luau; a second general-purpose interpreter is
not.

### Tentative recommendation

Adopt **Luau as the only v1 scripting language** and keep it behind a
`ScriptRuntime` trait. Defer **PUC Lua**, **LuaJIT**, and portability testing
out of v1. Revisit them only after the native scripting release is stable and
the corpus justifies the extra runtime.

This changes the design target from "run their code" to "translate their code
well." The important assets become:

- a stable, well-documented Halbarad API;
- deterministic parsers and mapping tables for each source client;
- a porting CLI that emits code plus diagnostics;
- a verification corpus later, after v1;
- an AI-friendly porting spec that the model can follow without inventing APIs.

The cost is a backend abstraction, a translation toolchain, and a test matrix.
That is cheaper than maintaining a compatibility runtime for every source
client, and it produces code that fits Halbarad instead of code that merely
tolerates it.

## Architecture shape

### Components

```mermaid
flowchart LR
  Wire[Connection] -->|all decoded server events| Host[ScriptHost]
  Host -->|match| Rules[Rule matcher: Rust]
  Host -->|event| Engine[Session engine]
  Engine -->|engine actions| Host
  Host -->|filtered / augmented actions| Shell[Shell / renderer]
  Host -->|inject input| Engine
  Host -->|send input / GMCP| Shell
  Shell --> Wire
  Timer[Scheduler] --> Host
```

Proposed crate boundary: `halbarad-script`.

- `ScriptedEngine<E>`: owns one engine and one host, implements `MudEngine`,
  and drives event dispatch, action rewriting, and outbound routing.
- `ScriptHost`: owns one runtime instance **per `ScriptedEngine`**, not per
  connection session. A reconnect keeps the same engine and script host; a new
  engine/MUD gets a new host. Here “session” means a sustained connection, not
  the lifetime of the engine.
- `RuleSet`: compiled triggers, aliases, macros, and timers. Matching is Rust.
- `ScriptEvent`: typed event input; all decoded server output, input,
  lifecycle, tick, and the engine's typed actions, not only rule matches.
- `ScriptAction`: typed action/display output; inject/send input, suppress or
  replace output, GMCP.
- `OutputId`: stable identity for one server line or prompt; suppression and
  replacement target it instead of matching text.
- `ScriptValue`: conversion boundary; avoid `serde_json::Value` on the hot path.

The existing `MudEngine` event/action port stays the engine boundary. Scripts
should not call terminal or connection internals directly; they emit actions.
The host sees every decoded server event, including lines that no rule matches.
Suppression/replacement is display-only; the engine still processes the
original prompt/secret/GMCP event. `InjectInput` re-enters the user pipeline;
`SendInput` is a final outbound line.

### Hot path

```text
server bytes
  -> connection decode
  -> host receives every server event
  -> engine line/prompt event
  -> rule matcher (literal/glob/regex, multiline state)
  -> only on match: build captures, call script callback
  -> collect actions
  -> host rewrites display actions by OutputId
  -> shell applies print/suppress/replace
  -> outbound dispatcher sends input/GMCP
```

Rules that do not match must not cross into the script runtime. This is the main
defense against the TinTin++ profile result. A literal or glob rule should never
compile a regex. Rust `regex` patterns are compiled once and cached; there is no
JIT or runtime regex compiler in v1.

### Porting compiler (post-v1)

The porting tool is separate from the runtime and is **not part of v1**.
Portability tests, fixture verification, and the PUC Lua oracle are deferred.

```text
source package
  -> source adapter (Mudlet XML/ZIP, MUSHclient XML, TinTin files)
  -> parser (Lua AST or DSL AST)
  -> porting IR
  -> versioned mapping tables
  -> Luau emitter
  -> code + diagnostics + fixup report
```

The compiler is deterministic and testable. The AI assistant consumes its
outputs and mapping spec; it does not replace the parser or invent API names.
This is the component that makes "mechanical porting" real later, but v1 does
not wait for it.

### Trigger and alias model

A rule needs at least:

- `id`, `name`, `group`, `priority`, `enabled`
- `kind`: substring, glob, regex, script predicate, multiline
- `pattern`, `case_sensitive`, `whole_line`
- capture mapping and named captures
- action: Lua callback, send text, replace/suppress, or chain
- multiline window and state
- source location and package owner

Matching order must be deterministic: priority, then group order, then
registration order. Suppression and replacement need explicit semantics so two
packages cannot fight invisibly.

Aliases need the same treatment for input: macro expansion, alias matching,
capture variables, command rewriting, and a loop/recursion guard. Compound
splitting belongs to the shell/composer and happens before macro/alias
expansion. Alias expansion may emit multiple actions but does not re-enter the
shell splitter.

### Script UI (post-v1)

No script-driven UI in v1. Scripts use `echo` and engine-owned GMCP/status.
When UI returns, do not expose raw terminal painting as the primary API. Use a
retained, declarative tree:

- `panel`, `text`, `gauge`, `list`, `input`, `overlay`
- dock slots and main/overlay regions
- style tokens, not arbitrary escape sequences
- text spans may carry ANSI/SGR for text fidelity

Scripts mutate the model; the renderer diffs and coalesces. This matches the
existing retained/differential renderer and prevents scripts from blocking or
corrupting the main screen. The Mudlet translation profile maps
`createLabel`, `createMiniConsole`, `Geyser.MiniConsole`, `Geyser.Gauge`, and
friends onto this model at port time. Perfect Geyser fidelity is not required
for the first release; documented translation gaps are.

### Engine authority

Scripts need to affect the session, not just display output:

- suppress, replace, or split a server line (display-only, by `OutputId`)
- rewrite or block an outbound command
- inject input through the user pipeline, or send a final command
- schedule timers
- read/write package state
- send/receive GMCP

That is a capability surface. Define it explicitly and keep it typed. Do not let
scripts mutate arbitrary engine internals; emit `ScriptAction`s. `SendInput` and
`InjectInput` are distinct capabilities, and suppression must not prevent the
engine from processing the original prompt/secret/GMCP state.

### Security model

Threat model:

- **Local scripts**: authored by the user; trusted by default, but still
  protected from accidental damage.
- **Shared packages**: untrusted; may be installed from a forum, repository, or
  game server.
- **Server-installed packages**: hostile by default; Mudlet's auto-install
  feature is a warning, not a model to copy blindly.

Minimum controls:

- Capability manifest per package: `fs.read`, `fs.write`, `net`, `process`,
  `clipboard`, `secrets`, `gmcp.send`. A `ui` capability is post-v1.
- Default deny for filesystem outside the package/profile directory, process
  execution, arbitrary network, and clipboard.
- No `loadlib`, `package.loadlib`, FFI, or bytecode loading in the default
  runtime.
- Secrets bypass scripts: password input must not produce script events, and
  must never be readable through a generic input hook.
- Per-callback time and instruction budget; memory cap; recursion limit;
  runaway timer kill.
- Package signatures or at least a trust prompt for server-installed packages.
- Process isolation for untrusted packages is a later option, not a substitute
  for capabilities.

LuaJIT's FFI is the main reason it cannot be the untrusted default. Luau is
more amenable to in-process restriction, but it is not automatically safe
without library and resource controls.

## Porting strategy (post-v1)

This is a post-v1 workstream. v1 ships native Luau scripting only; portability
tests, fixture verification, and the PUC Lua oracle are deferred.

"Mechanical porting" here means **source-to-source translation with
diagnostics**, not runtime compatibility. Verification is a later addition.

The pipeline:

1. **Extract**: unpack the source package and parse its native format
   (Mudlet `.mpackage`/XML, MUSHclient XML, TinTin command files).
2. **Parse**: build an AST for Lua or the source DSL. Do not translate with
   regular expressions.
3. **Normalize**: resolve client-specific concepts into a neutral porting IR:
   triggers, aliases, timers, events, variables, UI widgets, regex dialect,
   input/output hooks.
4. **Map**: apply a versioned source-client mapping table to the Halbarad API.
   Common calls translate directly; uncommon calls produce a diagnostic and a
   suggested replacement.
5. **Emit**: generate idiomatic Halbarad Luau, not a shim that imitates the
   source client.
6. **Report**: list translated constructs, rewritten semantics, unsupported
   APIs, and manual fixups with source locations.

A port is "mechanical" when steps 1-5 are deterministic and the report is
small. Verification/fixture testing is post-v1. It is not mechanical when the
user must reverse-engineer a runtime shim.

### What the AI assistant is for

The AI is a translator and reviewer, not the parser of record. The deterministic
tooling should provide:

- a compact porting spec per source client;
- AST-level edit operations;
- a mapping table with examples and caveats;
- a diff-oriented output format.
- A fixture/test harness is post-v1, not part of the initial scripting release.

The model can then do the judgment-heavy parts: choosing idiomatic Halbarad
patterns, rewriting awkward control flow, and explaining unsupported behavior.
It should not be asked to invent API names or guess event semantics.

### Mudlet first

Mudlet is the best first target:

- Its Lua source is close enough to Luau for AST translation.
- Package format is documented and ZIP-based.
- The API is large but well categorized.
- The ecosystem has many open-source packages to use as a corpus.
- Its UI layer is the hardest part, which makes it a good test of the porting
  report rather than a reason to build a compatibility runtime.

Suggested porting slices, in order:

1. Core: `send`, `echo`, `cecho`, `feedTriggers`, `getCurrentLine`, `matches`,
   `multimatches`, `selectString`, `replace`, `deleteLine`, `tempTrigger`,
   `tempAlias`, `tempTimer`, `killTrigger`, `killAlias`, `killTimer`.
2. Events: `registerEventHandler`, `raiseEvent`, `sysDataSendRequest`,
   connection events, GMCP events.
3. Persistence: `getMudletHomeDir`, profile variables, package metadata.
4. UI: labels, miniconsoles, gauges, Geyser subset.
5. Mapper/networking: explicitly out of scope until the core is stable.

### BlightMud as a smoke test

BlightMud is a good early translation target even though its ecosystem is
smaller:

- its Lua API is compact and documented;
- its regex dialect is Rust `regex`, so the v1 regex contract is directly
  usable;
- its plugins are simple `main.lua` repositories;
- its UI is terminal-native, so the translation is mostly logic, not Geyser.

It validates the pipeline before we take on Mudlet's UI surface. It is not a
substitute for the Mudlet corpus.

### MUSHclient second

Only if its Lua packages are in scope. Prioritize pure Lua logic, `Note`,
`ColourNote`, `Send`, variables, trigger/alias/timer management, and plugin
callbacks. Do not promise COM, Windows UI, or non-Lua engines.

### TinTin++ third

Build a parser for the command language and translate a documented subset:
aliases, actions, gags, highlights, substitutions, variables, `#if`, `#loop`,
simple functions, and classes. Preserve unsupported commands in a report. Do
not claim general TinTin translation coverage until the corpus runs.

### zMUD/CMUD later

Translate simple triggers, aliases, variables, and `#` commands. Treat parse
modes and GUI semantics as out of scope until proven otherwise.

## Research plan

### Phase 0: decisions

Resolve the questions in the next section. Without answers, the rest of the
plan can still prototype, but it cannot converge.

### Phase 1: corpus and API census

- Collect permissively licensed Mudlet, MUSHclient, and TinTin++ scripts.
- Build a corpus manifest with source, license, client version, and features.
- Count API usage, event usage, regex style, UI calls, and unsupported
  constructs.
- Rank translation work by frequency, not by API documentation order.
- Record representative scripts for future portability tests; fixtures are
  post-v1.

Deliverable: `plan/scripting-corpus.md` with counts and a top-50 API list.

### Phase 2: runtime benchmark

Build a benchmark harness before choosing a VM. Workloads:

1. 200k lines, 10 cached regex triggers, mostly non-matching.
2. 200k lines, 100 cached literal/glob rules.
3. 20k one-shot regex operations.
4. 100k alias matches with captures.
5. 1M Lua table/closure operations.
6. 1M Rust-to-Lua and Lua-to-Rust calls.
7. 1k active timers.
8. GMCP event storm.

Benchmark Luau interpreter vs Luau JIT only. PUC Lua, LuaJIT, and portability
tests are deferred. Measure p50/p99 latency, throughput, RSS, startup, binary
size, and allocation count. Treat the runtime choice as failed if it cannot
meet the line-latency target under a realistic rule set.

Deliverable: benchmark report and a `ScriptRuntime` spike.

### Phase 3: trigger engine prototype

- Implement literal, glob, and Rust `regex` rules.
- Compile patterns once and cache them; no JIT or runtime compiler.
- Add multiline state and deterministic ordering.
- Add a fast path that avoids capture allocation when the callback does not
  need captures.
- Benchmark against the TinTin++ workload shape.

Deliverable: `halbarad-script` rule matcher with a 200k-line benchmark.

### Phase 4: Mudlet translation pipeline (post-v1)

Deferred. v1 does not include portability tests or fixture verification.

- Implement the Lua AST parser, porting IR, and versioned Mudlet mapping table.
- Translate at least three real packages, including one with
  triggers/aliases/timers and one with UI.
- Translate PCRE patterns to Rust `regex` where possible; report PCRE-only
  features as manual fixups.
- Emit idiomatic Halbarad Luau, not a Mudlet shim.
- Produce an unsupported-construct report with source locations.
- Measure translation coverage and manual-fixup count.

Deliverable: translation report, not a source-compatibility claim.

### Phase 5: UI model spike (post-v1)

Deferred with the rest of script UI.

- Define the retained widget tree and dock/overlay slots.
- Map labels, miniconsoles, gauges, and a Geyser subset.
- Verify that scripts cannot block rendering or corrupt scrollback.
- Test resize, help overlay, and high-frequency updates.

Deliverable: UI API draft plus a working sample package.

### Phase 6: security and packaging

- Define the package manifest and capability model.
- Implement resource limits and secret isolation.
- Test a malicious package: filesystem escape, process spawn, infinite loop,
  memory growth, secret read, server auto-install.
- Decide whether process isolation is required for untrusted packages.

Deliverable: threat model and security test suite.

### Phase 7: design record

Write the accepted design: runtime, API, event model, rule semantics, package
format, porting tiers, and non-goals. Split irreversible choices into ADRs.

## Questions for you

These are the decisions that change the architecture. Defaults are what I will
use if you do not override them.

### Scope and porting

1. **Which clients are P1 porting targets?**
   Default: Mudlet first, MUSHclient second, TinTin++ third; zMUD/CMUD later.
   Use BlightMud as an early smoke test because its API and regex dialect are
   small and close to ours. If only Mudlet matters, the translation surface
   shrinks substantially.

2. **What does "mechanical conversion" mean?**
   Default: deterministic AST translation into a versioned porting IR, a
   source-client mapping table, generated Halbarad Luau, and a report of manual
   fixups. AI assists with judgment and rewrites; it is not the parser of
   record. Portability tests and fixture verification are post-v1. Not
   required: runtime shims or drop-in source compatibility.

3. **What fidelity is required for UI packages?**
   Default: core logic is translated; UI is best-effort with documented
   fixups. Alternative: pixel/behavior-compatible Geyser, which is a much
   larger project and would push us back toward emulation.

4. **Are zMUD/CMUD scripts in scope at all?**
   Default: no for the first release; translator subset later.

### Language and runtime

5. **Is Luau the native scripting language?**
   Default: yes. It is fast, sandbox-oriented, typed, and close enough to Lua
   5.1 that translation is practical.

6. **Is PUC Lua in v1?**
   Default: no. PUC Lua, differential tests, and portability verification are
   deferred. v1 ships Luau only.

7. **Is LuaJIT deferred?**
   Default: yes. Reconsider only if Luau misses the performance target for
   trusted profiles. Do not expose FFI or allow LuaJIT for untrusted packages.

8. **Do we want a typed scripting experience?**
   Default: yes. Emit untyped Luau first, then optionally add type annotations
   where they improve API discoverability and porting confidence.

9. **Do we need a custom DSL for simple rules?**
   Default: yes, but only as surface syntax compiled to the same rule IR/Luau.
   No second general-purpose interpreter.

**Resolved for v1:** the regex dialect is Rust `regex`. PCRE2, Oniguruma,
`fancy-regex`, and a PCRE compatibility layer are out of scope. PCRE-only
patterns become translation diagnostics and manual fixups.

### Security and execution

10. **Are shared packages untrusted by default?**
    Default: yes. Capability manifest, prompt on install, no process/network by
    default.

11. **Can the game server auto-install packages?**
    Default: no, or explicit per-server opt-in with a trust prompt.

12. **Can scripts read secrets or password input?**
    Default: no. Password input bypasses script events entirely.

13. **What are the resource limits?**
    Default: per-callback time/instruction budget, memory cap, recursion limit,
    timer budget. Exact numbers need benchmark data.

14. **Is process isolation required for untrusted packages?**
    Default: not initially; capabilities plus limits first. Revisit if the
    threat model demands it.

### Engine and input

15. **How much engine authority do scripts get?**
    Default: suppress/replace lines, rewrite/block outbound input, send commands,
    timers, package state, GMCP. No arbitrary engine internals.

16. **Is script UI in v1?**
    No. Deferred to v2; scripts use `echo` and engine-owned GMCP/status.

17. **Where do scripts sit relative to compound input and local commands?**
    Default: the shell/composer splits compound input, then the first matching
    alias runs once, then engine/local-command handling. Recursive alias
    expansion is not supported. Script `InjectInput` is one command and enters
    at macro expansion but does not invoke local commands; script `SendInput`
    bypasses the pipeline. Alias expansion may emit multiple actions but does
    not re-enter the shell splitter.

18. **Do scripts run per engine or per connection session?**
    Default: one runtime per `ScriptedEngine`/MUD. A reconnect preserves the
    engine and script host; a new engine/MUD gets a new host. Packages are
    shared read-only; explicit cross-engine APIs later.

### Performance and operations

19. **What is the line-latency target?**
    Default proposal: p99 under 1 ms for a 100-rule realistic profile on the
    reference machine, with no visible frame drop at 10 lines/s. This needs a
    real baseline before it becomes a requirement.

20. **What observability is required?**
    Default: stack traces with source locations, per-script timing, trigger
    match counters, hot reload, and a REPL/eval command.

21. **Is AI/ML access part of the scripting API now?**
    Default: no. Reserve an `ai` namespace, but do not let model calls enter the
    hot path or the security model prematurely.

## Open research questions

These are not user decisions; they are things the prototype must answer.

- Does Luau meet the latency target, or is LuaJIT needed for trusted profiles?
- How much of a real Mudlet package translates mechanically into idiomatic
  Luau, and how many manual fixups remain?
- Which Lua 5.1 constructs need semantic rewrites, and which can be rejected
  with a clear diagnostic?
- How much of Mudlet's API can be covered by a small core plus generated
  mapping tables?
- Can Geyser be translated well enough onto a retained widget tree, or does it
  require a compatibility widget layer as a translation artifact?
- What is the real cost of capture creation and Rust/Luau conversion per match?
- How many imported patterns need manual rewrites because Rust `regex` lacks
  lookaround, backrefs, conditionals, or recursion?
- Can multiline triggers be implemented without per-line allocation?
- What package capability model is strong enough to be meaningful but simple
  enough for package authors?
- How do we hot-reload a package without leaking timers or closures?
- What does a good error look like when a source API cannot be translated: fail
  the package, emit a stub with a diagnostic, or require a manual fixup?

## Non-goals for the first design

- Drop-in source compatibility with Mudlet, MUSHclient, or TinTin++.
- Runtime emulation of another client's API.
- PCRE2 or PCRE-compatible regex in v1; v1 uses Rust `regex` only.
- Portability tests, fixture verification, and a PUC Lua oracle in v1.
- Full Mudlet API parity.
- Pixel-compatible Geyser.
- A new general-purpose language.
- Multi-language plugin hosting.
- A mapper.
- Arbitrary native extensions or FFI.
- Server-pushed code execution without consent.
- AI model calls on the line-processing hot path.
