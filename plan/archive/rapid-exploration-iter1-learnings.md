# Rapid Exploration v1 — Learnings

**Status:** archived · historical v1 learnings
**Last updated:** 2026-12-07
**Still relevant:** real-play/PTY verification, telnet negotiation, prompt-as-partial-line, GMCP leverage, AI side-panel + room cache, read-only safety, scope discipline.
**Code archive:** v1 implementation is preserved on `rapid-exploration`; `main`
is the clean rebuild.
**Baseline commits:** `5c83623` (original main) · `bab3c67` (initial client) ·
`2feea5c` (command-input v1)

This file records what the first rapid-exploration slice built, what held up,
what broke only under real use, and what we intentionally left open. Update it
as decisions and experiments evolve.

**Related:** architecture questions and threading decisions live in
`plan/archive/architecture-iter1.md`.

---

## 1. Purpose of v1

Build a playable, genuinely modern MUD client slice rather than a protocol
parity project:

- real telnet connection and ANSI rendering
- a native TUI that can replace a basic telnet client
- streaming AI enrichment that feels part of the client
- persistent local memory so AI output becomes cheaper and faster over time
- enough structure to test protocol, UI, AI, and persistence independently

Non-goals: MCCP2/MXP/MSP, maps, scripting DSL, character automation, embedded
inference, protocol parity.

---

## 2. What exists

| Crate | Responsibility |
|---|---|
| `halbarad-core` | TCP/telnet session, IAC negotiation, ANSI/SGR + UTF-8 parsing, prompt/line buffering, GMCP, NAWS resize |
| `halbarad-ai` | provider trait, streaming SSE client, OpenAI-compatible transport, demo provider, fast/deep prompt builders |
| `halbarad-store` | SeaORM 2 + SQLite: room observations and Oracle notes |
| `halbarad` | ratatui client: scrollback, input/history, local echo, password masking, status, Oracle panel |
| `mock-mud` | deterministic MUD server for protocol/UI/persistence tests |

```mermaid
flowchart LR
  MUD[(MUD server)] <-->|telnet + GMCP| Core[halbarad-core]
  Core <-->|styled lines, prompts| UI[halbarad TUI]
  UI --> AI[halbarad-ai]
  AI -->|SSE| Fast[fast provider]
  AI -->|SSE| Deep[deep provider]
  UI <--> Store[halbarad-store / SeaORM]
```

### User-facing surface

- connect with `halbarad host:port`
- scrollback with ANSI colour/truecolor, input history, paging
- client commands use `#` (`#help`, `#connect`, `#ai room`, `#quit`)
- colon-prefixed MUD commands pass through unchanged
- bare Enter sends CRLF
- local echo of MUD-bound lines in scrollback
- password-looking prompts mask input and stay out of scrollback/history
- Oracle panel (`F2`) with automatic room digests and `#ai ask`
- cached room memory across process restarts

---

## 3. What was actually verified

- `cargo test --workspace`: 50 tests passing at `2feea5c`
- `cargo clippy --workspace --all-targets -- -D warnings`: clean
- `cargo fmt --all -- --check`: clean
- release build succeeds
- TUI under a PTY (pyte) against `mock-mud`: rendering, movement, GMCP updates,
  Oracle streaming, room memory across restarts
- local chunked-SSE OpenAI-compatible server: fast and deep streaming both work
- real Aardwolf connection (`play.aardwolf.com:23`): ASCII art renders, telnet
  negotiation works, a typed character name is delivered and answered by the
  server
- SeaORM rows inspected directly after PTY runs: rooms, visits, notes

Not yet verified end-to-end:

- Aardwolf/Achaea in-world GMCP room flow and Oracle digests (no test character)
- a real local model backend; only a fake SSE server and the demo provider
- password prompts against a live server
- MCCP2-required servers

---

## 4. Learnings

### 4.1 Telnet is the hard part

- Telnet is a negotiation protocol, not a text socket. IAC sequences, split
  packets, subnegotiations, TTYPE/NAWS/CHARSET, and GMCP consume most of the
  protocol complexity.
- Refusing MCCP2 is acceptable for Aardwolf but remains a compatibility risk.
  Servers that insist on compression will fail.
- GMCP is high-leverage: `Room.Info` and `Char.Vitals` turn raw text into
  structured context for AI and status. Without GMCP, automatic enrichment has
  nothing reliable to trigger on.
- Telnet negotiation responses must be idempotent and must not loop. Tracking
  local/remote option state matters.

### 4.2 A MUD needs a text-stream parser, not a terminal emulator

- ANSI/SGR plus CR, LF, CRLF, backspace, tabs, and prompt-as-partial-line is
  enough for normal MUD play.
- Full VT cursor emulation would have been wasted effort for v1.
- Prompt handling is a product concern: the server prompt is an incomplete line,
  not scrollback until the next newline.
- Local echo interacts badly with server prompts and server-side echo. v1 chose
  unconditional local echo; duplicate output remains a known tradeoff.

### 4.3 AI enrichment is a UX/latency subsystem

- “Chat with a model” was not enough. The useful product shape was:
  - a `fast` slot for frequent, cheap room digests
  - a `deep` slot for explicit questions
  - streaming into a side panel
  - automatic digests only after room state settles
- Room-memory caching is essential. A digest saved in SeaORM and rendered on
  revisit within 15 minutes makes the Oracle feel instant and avoids needless
  model calls.
- The most valuable prompt is constrained: room/area/exits/vitals plus a bounded
  slice of visible text, with a fixed output shape (`Scene` / `Noticed` / `Try`).
- Screen text is untrusted input. The system prompt must tell the model to ignore
  instructions embedded in game output.

### 4.4 Provider abstraction paid for itself immediately

- One OpenAI-compatible provider reaches Ollama, llama.cpp server, LM Studio,
  vLLM, OpenRouter, and other compatible APIs.
- A demo provider made the UI testable offline and keeps the client usable with
  no model configured.
- Streaming SSE parsing needs explicit handling for split lines, role-only
  deltas, API errors, malformed chunks, and `[DONE]`.
- Embedded inference is still absent. “Local” currently means a local HTTP
  server, not a bundled runtime.

### 4.5 Real play exposed UX bugs that mock-server tests missed

- Bare Enter was silently dropped because submission returned early on empty
  input. Fixed to send CRLF.
- Sent lines were invisible during login because there was no local echo.
  Fixed with a `> ` scrollback echo.
- Using `:` as the client-command prefix collided with MUD commands. Switched to
  `#`.
- Password input was visible and could enter history/scrollback. Added
  prompt-text masking for `password` / `passphrase` / `passcode` / `pass code`.
- The big lesson: a client that renders correctly is not the same as a client
  that feels correct to type in. Real login prompts and command entry are the
  fastest way to find this class of bug.

### 4.6 TUI verification needs two layers

- ratatui `TestBackend` is good for layout, state, and rendering assertions.
- PTY runs with pyte are necessary for actual terminal behaviour, key dispatch,
  streaming redraws, and real-server edge cases.
- A fake streaming provider plus SQLite assertions creates a reliable
  end-to-end loop without depending on an external model or MUD.

### 4.7 Persistence is a product feature

- SeaORM was a hard dependency from `AGENTS.md`; using it for room visits and
  Oracle notes made it immediately useful rather than ceremonial.
- The current schema is intentionally small:
  - `rooms`: game id, name, area, exits JSON, visits, first/last seen
  - `oracle_notes`: room, slot, label, title, body, created timestamp
- Cached notes are a performance feature, a continuity feature, and a future
  substrate for world knowledge.
- Keying notes by room name is acceptable for v1, not for a multi-server world
  model. Server identity and stable room IDs come later.

### 4.8 Safety boundaries belong in the architecture

- Remote providers are opt-in (`ai.allow_remote = true`); localhost is allowed.
- The Oracle is read-only: no tool calls, no MUD actions, no autonomous loop.
- The model sees only parsed visible text, not raw socket traffic or hidden
  server state.
- Password masking is a heuristic based on the current prompt text, not a proper
  telnet ECHO-driven secret-input state machine. Treat it as a safety net, not a
  guarantee.

### 4.9 Scope discipline beat protocol completeness

- The differentiator is the Oracle + memory layer, not telnet feature count.
- Refusing MXP/MCCP2/MSP and skipping maps/triggers is acceptable while the
  product thesis is unproven.
- A vertical slice with real persistence and real streaming was more valuable
  than broad but shallow protocol support.

---

## 5. Decisions worth preserving

| Decision | Rationale |
|---|---|
| `#` client-command prefix | `:` is common in MUD input; avoid collision; colon lines now pass through |
| Local echo unconditionally in v1 | Real play proved it is essential; duplicate suppression deferred |
| Bare Enter sends CRLF | Necessary for MUD menus and prompts |
| Fast/deep provider slots | Cheap frequent enrichment vs explicit reasoning |
| OpenAI-compatible HTTP first | Covers local and remote backends without binding to one runtime |
| SQLite via SeaORM | Hard project dependency; zero-service local persistence |
| Room notes cached for 15 minutes | Instant revisits; limits cost and latency |
| Read-only Oracle | Keeps AI out of the action loop; lowers risk and prompt complexity |
| No full VT emulator | Cost not justified for normal MUD traffic |

---

## 6. Known gaps and risks

- No embedded inference runtime. Local models require an OpenAI-compatible
  sidecar.
- Automatic Oracle digests require GMCP `Room.Info`; no heuristic room
  segmentation yet.
- No MCCP2, MXP, MSP, or MSSP.
- No TLS.
- No deduplication for servers that echo commands; local echo may duplicate.
- No escape for MUD lines beginning with `#`; the client owns that prefix.
- Password masking only checks the current prompt line; a newline-terminated
  prompt or unusual wording can evade it.
- No transcript persistence, entity graph, map, trigger engine, or scripting.
- Database keyed by room name; no server identity or migration framework.
- Prompt injection is mitigated by instruction, not structurally isolated.
- No automated test against a live MUD or a real local model.

---

## 7. Next experiments, in order

1. **Embedded local inference** — add a llama.cpp/MLX provider behind the existing
   `Provider` trait; eliminate the sidecar requirement.
2. **GMCP-less room detection** — prompt/room-transition heuristics for the many
   MUDs that do not expose structured room events.
3. **Transcript + entity graph** — persist lines/events/entities, not only room
   notes; enable search, maps, and long-term continuity.
4. **Echo dedup + `#` escape** — polish command handling and remove duplicate
   local/server echoes.
5. **MCCP2** — improve compatibility with busy servers.
6. **Secret-input state machine** — track telnet ECHO changes and mask reliably,
   not by prompt substring.

---

## 8. Questions to resolve next

- What model footprint is acceptable on-device, and which runtime (llama.cpp,
  MLX, other) should be the first-class local adapter?
- Should automatic room enrichment run for every room, or only on demand after
  the first visit?
- Should the Oracle emit structured JSON for UI annotations, or remain plain
  text?
- What is the right dedup policy when both the client and server echo?
- How should world identity be scoped for persistent memory: server + room id,
  server + name, or a user-defined world?
- Which events belong in the transcript store without turning it into a log sink?

---

## 9. Third-party dependency notes

Sixteen direct third-party crates; roughly 225 unique packages in the normal
dependency graph. Most of the transitive weight comes from HTTP/TLS, SQLx/SeaORM,
and ratatui defaults.

| Crate | Version | Used for | Verdict |
|---|---:|---|---|
| tokio | 1.54.1 | runtime, TCP, mpsc, timers, select | excellent; no friction |
| ratatui | 0.30.2 | TUI, layout, TestBackend | strong; split-crate/feature friction |
| crossterm | 0.29.0 | terminal events, raw mode, resize | good; EventStream/Paste features are opt-in |
| reqwest | 0.13.5 | streaming OpenAI-compatible HTTP | reliable; heavy TLS tree, feature churn |
| futures-util | 0.3.34 | StreamExt, BoxStream | fine; needs explicit `std` when defaults off |
| async-stream | 0.3.6 | SSE/demo stream construction | excellent ergonomics; one macro/edition wart |
| serde | 1.0.229 | config/entity/request derives | invisible, clean |
| serde_json | 1.0.154 | GMCP, config, SSE payloads | invisible, clean |
| toml | 1.2.3 | config file | clean; odd version metadata only |
| thiserror | 2.0.21 | typed library errors | clean |
| anyhow | 1.0.105 | app-level error propagation | clean |
| clap | 4.6.10 | CLI parsing | clean derive API |
| dirs | 7.0.0 | config/data paths | clean |
| utf8parse | 0.2.2 | incremental UTF-8 across packets | tiny and exact; low-level by design |
| unicode-width | 0.2.3 | tab stops, cursor columns | tiny and correct |
| sea-orm | 2.0.4 | SQLite room/note persistence | clean query API; 2.0 schema API rough edges |

Notable transitive stacks:

- HTTP/TLS: `hyper`, `rustls`, `aws-lc-rs`, `aws-lc-sys`, `tower`, `tower-http`,
  `url`.
- SQLite/ORM: `sqlx` 0.9.1, `sea-query`, `sea-orm-macros`, `libsqlite3-sys`,
  `flume`.
- TUI: `ratatui-core`, `ratatui-widgets`, `ratatui-crossterm`, `instability`,
  `kasuari`, `compact_str`, `unicode-truncate`, `unicode-segmentation`.
- Async/events: `futures-*`, `mio`, `signal-hook`.

### Particularly clean

- `tokio`: `select!`, split TCP stream, mpsc, and spawn composition all behaved.
- `serde`/`serde_json`/`toml`: configuration and protocol payloads were
  frictionless.
- `clap`, `anyhow`, `thiserror`, `dirs`: no ceremony, no surprises.
- `utf8parse` + `unicode-width`: tiny, purpose-built, and exactly right for
  packet-split text and terminal columns.
- `async-stream`: the cleanest way to turn SSE/chunk parsing into a stream.

### Rough edges

- `reqwest` 0.13 renamed the TLS feature (`rustls`, not 0.12's `rustls-tls`);
  `Response::text()` consumes the response, requiring a branch restructure.
  The `bytes_stream()` API itself is good. Pulling `aws-lc-sys` makes cold
  builds heavy.
- `sea-orm` 2.0 is a new major with shifting schema/entity conventions. The
  `Schema` builder returns `&mut TableCreateStatement` and `ConnectionTrait::execute`
  wants a `StatementBuilder`, not a built `Statement`; compile iteration was
  required. The typed entity/query API is otherwise pleasant. SQLite/SQLx adds a
  large dependency tree.
- `ratatui` 0.30 is split into multiple crates and uses an explicitly unstable
  `rendered-line-info` feature for `Paragraph::line_count`, which the bottom-
  anchoring scroll logic needed. Default features also pull calendar/time
  machinery we do not use.
- `crossterm` with `default-features = false` requires remembering
  `event-stream` and `bracketed-paste` explicitly.
- `async-stream` plus Rust 2024 let-chains produced a macro-expansion edition
  complaint; clippy then suggested the exact let-chain that failed. Solved with
  `Option::filter` and no let-chain inside the macro.
- `futures-util` with default features disabled needs `std` enabled for
  `BoxStream`/`StreamExt` use.
- Test-only PTY verification used Python `pyte`; it is not linked into the
  binary.

### Dependency hygiene for iteration 2

- Disable ratatui default features and enable only `crossterm`,
  `unstable-rendered-line-info`, and required layout/widget features.
- Evaluate a lighter TLS provider/build configuration for reqwest; HTTPS is
  still required for third-party APIs.
- Consider replacing manual SSE parsing with a small dedicated SSE crate only if
  it removes more code than it adds.
- Keep SeaORM (hard project dependency), but plan explicit migrations and
  server-scoped world identity.

## 10. Update log

- **2026-12-06** — Initial v1 learnings recorded. Captures the five-crate
  architecture, real-server login finding, command-input fixes, local echo,
  password masking, Oracle/provider design, SeaORM room memory, and next
  experiments.
- **2026-12-06** — Added third-party dependency review: clean wins, rough edges,
  transitive weight, and dependency-hygiene candidates.
- **2026-12-06** — Started `plan/archive/architecture-iter1.md` for execution-model and
  open architecture questions, including the OS-thread vs task-concurrency
  decision.
