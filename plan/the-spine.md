# The Spine — Component Contracts

**Status:** living architecture index
**Last updated:** 2026-12-06
**Canonical source:** `src/component_traits.rs` and `crates/halbarad-engine/src/lib.rs`
**Related:** `plan/architecture-iter1.md`
**Renderer design:** `plan/the-stream.md`

The Spine is the one file a newcomer should read to derive a useful mental model
of Halbarad. It contains the high-level component shapes and the tiny shared
domain vocabulary. Implementations, adapters, protocol details, and policy live
elsewhere.

## Source layout

```
src/
  component_traits.rs   ← The Spine: canonical contracts
  lib.rs                ← re-exports contracts, shell, events, and adapters
  main.rs               ← in-memory demo, Telnet default, tcp:// raw mode
  demo.rs               ← InMemoryConnection and DemoEngine
  shell/
    mod.rs
    actions.rs          ← engine action vocabulary re-export
    state.rs            ← shell state, prompt tracking, compose
    run.rs              ← UserInterface implementation and render loop
  tcp.rs                ← plain-text TCP line connection
  telnet.rs             ← async Telnet adapter over TcpStream
  engine.rs             ← compatibility re-export of halbarad-engine
  events.rs             ← compatibility re-export of engine events
crates/
  halbarad-engine/      ← stateful MUD session engine and action/event vocabulary
    src/lib.rs
    src/session.rs
    src/events.rs
    src/actions.rs
  halbarad-renderer/    ← main-screen terminal renderer implementation
    src/lib.rs
    src/pinned.rs
    src/renderer.rs
    src/composer.rs
    src/help.rs
    src/history.rs
    src/stream.rs
    src/terminal.rs
    src/text.rs
    examples/           ← PTY smoke/demo binaries
  halbarad-telnet/      ← transport-free Telnet codec/negotiation crate
    src/lib.rs
    src/codec.rs
    src/session.rs
    src/protocol.rs
    src/extensions.rs
    src/prompt.rs       ← CR/ANSI-aware prompt line assembly
tests/
  contracts.rs          ← compile-check mock implementations of every trait
```

The root package holds The Spine and the shell composition. `halbarad-renderer`
is an implementation crate behind `UserInterface`; it must not depend on the app,
contracts, MUD protocol, AI, or persistence. It is not a contract in The Spine.

`halbarad-engine` owns `SessionEngine`, the engine action/event vocabulary, and
the `MudEngine` port. `TerminalShell<C, E>` composes `PinnedRenderer`,
`Composer`, `HelpPane`, and `StreamBuffer` over a generic
`MudConnection`/`MudEngine` pair.
Connections emit typed `ConnectionEvent`s: completed lines, live GA prompts,
ready-for-input signals, and raw extension subnegotiations.

`InMemoryConnection` and `DemoEngine` are the local demo transport/policy.
`SessionEngine` is the stateful session/action engine for readiness, ECHO/SGA,
password prompts, GMCP, MSDP/MSSP, and real local input/submit policy. The shell wraps connection events as
`EngineEvent::Connection` and feeds submitted input as `EngineEvent::Input` or
`EngineEvent::SecretInput`. `TcpConnection` is raw CRLF text; `TelnetConnection`
uses the `halbarad-telnet` codec/session for negotiation, NAWS, terminal type,
MCCP2 decompression, and MCCP3 client-to-server compression. Telnet extensions
beyond the current crate scope remain raw subnegotiation events.

`MudEngine` now lives with the engine implementation because the engine is a
substantial subsystem. The remaining connection/UI ports stay in the root
contracts file until a second shell or connection crate needs them.

## Initial contracts

| Contract | Owns | Must not know about |
|---|---|---|
| `MudConnection` | transport, telnet negotiation, byte-to-event decoding, line endings, raw-key send, resize, secret-line send policy | UI, game semantics, AI, persistence |
| `MudEngine` | pure semantic state machine: apply events, produce actions | I/O, async, terminal, storage, providers |
| `UserInterface` | terminal, input, rendering, run loop, composition | protocol internals, game rules, persistence schema |

Data flow:

```mermaid
flowchart LR
  UI[UserInterface] -->|events| Engine[MudEngine]
  Engine -->|actions| UI
  Conn[MudConnection] -->|decoded events| UI
  UI -->|send_line / resize| Conn
```

`TelnetConnection` is deliberately **not** a top-level contract. Telnet is a
protocol adapter behind `MudConnection`. If raw transport needs a seam, it lives
internally as a `Transport`/`AsyncRead + AsyncWrite` detail, not in The Spine.

## Rules for adding a trait

A trait belongs in The Spine only if it has at least one of:

- a test double,
- a second meaningful implementation,
- a process/thread boundary,
- an irreversible dependency inversion.

Otherwise use a concrete type.

Also:

- No framework types: no `ratatui`, `crossterm`, `tokio`, `reqwest`, SeaORM, or
  telnet parser types in signatures.
- Prefer associated types or small domain types over `String` soup.
- Document ownership, invariants, and failure semantics for every trait.
- Keep async at the connection/UI boundary. The engine stays synchronous.
- `impl Future + Send` methods are not dyn-compatible; use generics until dynamic
  dispatch actually earns its cost.
- Keep the file small enough to read in one sitting. If it needs sections, split
  carefully while preserving this file as the index.
- Every trait must remain implementable by a no-I/O mock in
  `tests/contracts.rs`.

## What does not go here

- Telnet state machine and negotiation code
- ANSI/UTF-8 parsing
- ratatui widgets, layouts, event streams
- SeaORM entities, SQL, migrations
- HTTP/SSE model providers
- prompt text, model policy, Oracle behavior
- application configuration

Those are implementations and adapters. They may depend on The Spine; The Spine
must not depend on them.

## Evolution process

1. Add or change the contract in `src/component_traits.rs`.
2. Update the mock implementations in `tests/contracts.rs`.
3. Update this document if ownership or data flow changed.
4. Get the contract compiling before writing an implementation.
5. Only then build the adapter/component behind it.

## Relationship to the AQ list

The Spine defines component boundaries. It does not settle open architecture
questions such as AQ-1 (thread budget) or AQ-3 (SQLite scheduling). Those remain
in `plan/architecture-iter1.md`.
