# Architecture — Iteration 1

**Status:** archived · historical v1 topology and deferred design space
**Last updated:** 2026-12-07
**Related:** `plan/archive/rapid-exploration-iter1-learnings.md`
**Interface index:** `plan/archive/the-spine.md`
**Model roles:** `plan/ai-model-thinking.md` (advisory; not tracked as an AQ)
**Implementation archive:** v1 code is preserved on `rapid-exploration`; `main`
is the clean rebuild.

This is the retained decision space for iteration 1. It records the archived v1
execution model, provisional decisions, and deferred questions for future
iterations. Current implementation boundaries live in `plan/architecture.md`;
current priority and status live in `plan/backlog.md`.

> Behaviour described below refers to the v1 implementation archived on
> `rapid-exploration` unless marked otherwise.

---

## 1. V1 topology (archived)

```mermaid
flowchart TB
  Term[Terminal input/events] --> UI[UI event loop]
  UI -->|commands| Session[Session task]
  Session <-->|telnet/GMCP| MUD[(MUD server)]
  Session -->|lines, prompts, GMCP| UI
  UI -->|prompts/context| AI[AI task]
  AI -->|SSE| Provider[fast/deep provider]
  AI -->|deltas| UI
  UI -->|room observations, notes| Store[Store tasks]
  Store <--> SQLite[(SQLite via SeaORM)]
  UI --> Draw[ratatui frame]
```

The UI is the integration hub. `halbarad-core` does not know about AI or
persistence. `halbarad-ai` does not know about telnet. `halbarad-store` does not
know about the UI. All cross-component communication in the app goes through an
`AppEvent` channel plus a command channel to the session.

---

## 2. V1 execution model (archived)

| Unit | What it does | OS thread? |
|---|---|---|
| Tokio worker pool | drives all async tasks | yes, runtime-managed |
| UI loop | crossterm events + `AppEvent` receive + redraw | no, Tokio task |
| Session pump | `tokio::select!` over TCP reads and command channel | no, Tokio task |
| AI stream | one spawned task per active request; abort previous on new request | no, Tokio task |
| Room-memory load | spawned task: observe room, query latest note, emit event | no, Tokio task |
| Auto-room debounce | short-lived sleep task per room change | no, Tokio task |
| Note persistence | short-lived task after a successful digest | no, Tokio task |
| SQLite / SQLx | SeaORM query execution | implementation-managed; not profiled |
| crossterm event stream | terminal input as an async stream | implementation-managed; not profiled |
| local provider | HTTP/SSE client over Tokio | no dedicated OS threads in our code |

The binary uses `#[tokio::main]` with the multi-thread runtime. Worker count is
the Tokio default (available parallelism), not explicitly capped. There are no
hand-written OS threads, no thread-per-connection, and no thread-per-AI-request
design.

Important distinction: spawning Tokio tasks is cheap and is not the same as
spawning OS threads. The client already uses task-level concurrency liberally.
The open question is how many OS threads should back that work, especially once
local inference lands.

---

## 3. Provisional decisions

| Decision | Status | Rationale |
|---|---|---|
| Multi-thread Tokio as current runtime | provisional | I/O-bound client; simplest correct model; default worker count not yet measured |
| One session task per connection | keep for now | `select!` over read/write avoids lock-heavy shared state |
| One active AI request at a time | keep for now | avoids token storms; new request or room change aborts stale digest |
| Room auto-digest debounced | keep | waits for screen output to settle and avoids duplicate calls |
| Store writes as short-lived tasks | keep for now | writes are small; UI must not block |
| UI remains the integration hub | provisional | simple event routing; may need actor extraction if app state grows |
| Process-local SQLite via SeaORM | keep | hard project dependency; zero external service |
| Local inference out of process for now | provisional | provider abstraction; avoids thread/runtime coupling until measured |

---

## 4. Open questions

### Active for v0.1.0

| ID | Question | Current lean | Priority |
|---|---|---|---|
| AQ-1 | Minimize OS threads or use multi-threading liberally? | task-level liberal; cap OS threads only after measurement | high |
| AQ-3 | How should SQLite access be scheduled: async pool, `spawn_blocking`, or a dedicated DB thread? | measure first; likely dedicated bounded execution | high |
| AQ-4 | Event-driven redraw or fixed-frame tick? | event-driven with coalescing | medium |
| AQ-6 | When does the app hub need to become actors/services? | after state or feature count grows | medium |
| AQ-9 | What observability belongs in the binary? | file-backed tracing + optional metrics | medium |
| AQ-11 | Main-screen native scrollback + live dock, or alternate-screen TUI? | main-screen with a custom crossterm renderer; prototype first | high |

### Deferred beyond v0.1.0

| ID | Question | Reason |
|---|---|---|
| AQ-2 | Embedded inference ownership: runtime vs. sidecar | model/inference work is out of v0.1.0 scope; see `plan/ai-model-thinking.md` |
| AQ-5 | AI request queue/cancel/concurrency policy | AI scope deferred; current one-active behavior remains in the experimental code |
| AQ-7 | World/room identity for persistent memory | explicitly deferred out of v0.1.0 |
| AQ-8 | Trust boundary and secret input | deferred with AI scope |
| AQ-10 | Single binary vs. model sidecar packaging | deferred with AI scope; see `plan/ai-model-thinking.md` |

---

## AQ-1. Threads: minimize or liberal multi-threading?

### Framing

The client is mostly I/O, but it has several latency-sensitive paths:

- terminal input and redraw
- TCP reads and command writes
- AI stream parsing and UI updates
- SQLite reads/writes
- future local model inference

A MUD client should feel instant while typing. Local inference can saturate every
core if allowed. Those goals conflict.

### Options

**A. Default multi-thread Tokio, current model.**
- Pros: simplest, responsive, no custom scheduling, SQLx/reqwest work as designed.
- Cons: worker count = cores even when idle; memory/thread count less lean;
  local inference would compete with UI/session unless separated.

**B. Capped multi-thread Tokio (e.g. 2–4 workers) + `spawn_blocking` for SQLite.**
- Pros: predictable OS thread count, lower idle footprint, keeps async structure.
- Cons: a slow model/DB operation cannot use spare cores; needs tuning; blocking
  pools are additional threads anyway.

**C. Current-thread runtime + dedicated threads for blocking work.**
- Pros: minimal async worker threads; explicit control.
- Cons: all async I/O shares one thread; a CPU-heavy parser or JSON operation can
  stall the UI; complexity increases. Not attractive for streaming + DB.

**D. Split budgets by process.**
- Client runtime capped; model server (llama.cpp/MLX/Ollama) gets its own
  process and thread budget.
- Pros: fault isolation, simple CPU budgeting, model crash does not kill client.
- Cons: packaging/UX; latency; IPC; process lifecycle supervision.

**E. Task-level liberal, OS-thread-level bounded.**
- Spawn tasks freely; explicitly limit runtime workers and blocking pools;
  isolate model execution.
- This is the likely long-term shape.

### Current lean

Use task-level concurrency liberally. Do **not** micro-optimize OS thread count
by hand yet. First measure the actual thread count and CPU/latency of the current
multi-thread runtime in three states: idle, connected, streaming. Then decide
whether to cap workers. When embedded inference lands, assume it needs exclusive
CPU/thread control and either give it a dedicated runtime or a separate process.

Acceptance criteria for the decision:

- keystroke-to-echo latency stays imperceptible
- no frame drops while streaming AI output
- idle CPU is near zero
- thread count is explainable and bounded
- local inference throughput is not starved
- cancellation and process teardown are deterministic

### Experiments

1. Count OS threads (`ps -M`, Instruments, or `/proc` on Linux) idle / connected /
   streaming.
2. Record Tokio worker count and blocking-pool usage.
3. Compare default multi-thread vs 2-worker runtime for input latency and CPU.
4. Profile SQLite writes under rapid room changes.
5. Add a future embedded-provider test with a fixed thread budget.

---

## AQ-2. Embedded inference ownership (deferred beyond v0.1.0)

Model-role assumptions and thread/process implications are tracked in
`plan/ai-model-thinking.md`.

Open choices:

- in-process llama.cpp/MLX with its own thread pool
- dedicated local model process managed by the client
- external Ollama/llama-server endpoint as today

Concerns: CPU contention with UI, memory pressure, cancellation, model swapping,
startup time, crash isolation, security of loading model files, and shipping
model assets. The provider abstraction can hide transport, but not resource
ownership.

Current lean: keep the client’s runtime responsive; treat local inference as a
separate process or at least a separately budgeted runtime. Do not let a
token-generation loop share the UI task.

---

## AQ-3. SQLite scheduling

`SeaORM`/SQLx hides the details of SQLite’s synchronous execution. Open questions:

- Does SQLite work currently run on Tokio workers or blocking threads?
- Does the connection pool size interact badly with rapid room changes?
- Should writes be serialized through a single DB task?
- WAL mode, busy timeout, and durability settings are not yet specified.
- Schema creation uses the in-code `Schema` API; migrations are not set up.

Current lean: keep writes off the UI path; introduce a dedicated bounded DB
executor or explicit `spawn_blocking` after measuring. Move to migrations before
the schema grows.

---

## AQ-4. UI redraw model

Current approach: redraw after each input or app event, no fixed tick. AI deltas
and network lines trigger frames. Scrolling and cursor updates are event-driven.
Screen ownership is a separate question; see AQ-11.

Risks: token storms can cause excessive frames; a future spinner or timed status
needs a tick; coalescing policy is implicit. Open question: redraw on every
delta, coalesce within a short interval (e.g. 30–60 Hz), or use a frame budget.

Current lean: keep event-driven; add coalescing if a real model produces visible
frame pressure.

---

## AQ-5. AI request policy (deferred beyond v0.1.0)

Current: one active request; starting a new request aborts the old task. Room
change aborts a stale room digest but leaves a user question running. Auto-room
is skipped when something is already active.

Open: should queued questions run sequentially? Should auto-digests be cancelled
by any user request? Should responses be cached apart from room notes? Should
the model see inbound commands as context?

Current lean: one active request, explicit user intent wins, stale room digests
are cancelable, room notes are the only persisted model output.

---

## AQ-6. App hub vs actors

`App` currently owns screen state, input, session command channel, AI state,
Oracle state, and persistence coordination. This is manageable at iteration 1
but will not scale indefinitely.

Possible seams: session actor, Oracle actor, store actor, UI state store. Do not
extract until there is a second consumer or testing pain. The event channel is
already the actor boundary in disguise.

---

## AQ-7. World and room identity (deferred beyond v0.1.0)

Current persistence keys rooms by name and notes by room name. This is not
sufficient for:

- multiple MUDs
- same room name in different areas
- room renames/instances
- revisits where only the name is stable and GMCP `num` is absent

GMCP provides `num` when available; many MUDs do not. Options: server address +
game room id, server + area + name, or a user-defined world profile. This blocks
a proper entity graph.

---

## AQ-8. Trust and isolation (deferred beyond v0.1.0)

Current: screen text is untrusted; remote AI is opt-in; Oracle is read-only;
password masking is prompt-text based.

Open: proper telnet ECHO state for secret input, outbound data redaction,
provider-specific retention policies, prompt-injection testing, sandboxing the
model process, and whether any future tool/action loop is acceptable.

---

## AQ-9. Observability

There is no structured logging or metrics yet. Debugging a TUI currently relies
on unit tests and PTY captures. Open: `tracing` to a file, optional SQLite/queue
metrics, Tokio task instrumentation, frame timing, and thread naming. Must not
write logs to the terminal.

---

## AQ-10. Packaging (deferred beyond v0.1.0)

Single binary is simplest, but local inference changes the resource and crash
model. Options: bundle runtime + models, manage a child process, or require an
external endpoint. This decision affects architecture more than packaging.

---

## AQ-11. Screen ownership and renderer model

**Direction (spike in progress):** use a main-screen, native-scrollback renderer
with a live dock, implemented directly on crossterm in
`crates/halbarad-renderer`. ratatui is not the primary shell. The alternate
screen is reserved for temporary fullscreen overlays.

Full research, terminology, architecture, options, invariants, and spike plan:
`plan/architecture.md`.

Remaining decision: resize policy and the exact diff/history protocol after the
renderer spike.

---

## 5. V1 near-term actions (historical)

These actions belonged to the v1 implementation. New work is tracked in
`plan/backlog.md`.

1. Instrument thread count and CPU in idle/connected/streaming states.
2. Decide whether to cap Tokio workers for the client runtime.
3. Add file-backed tracing before the next live-server debugging pass.
4. Add redraw coalescing only if measured streaming frames cause pressure.
5. Spike the main-screen crossterm renderer: native scrollback, dynamic dock,
   help pane, streaming live tail, and resize behavior. See
   `plan/architecture.md`. No alternate screen for normal play.
6. Keep AI/model work and world identity out of v0.1.0; see the deferred AQs and
   `plan/ai-model-thinking.md`.

---

## 6. Decision log

- **2026-12-06** — Created architecture open-questions log. Provisional position:
  task-level concurrency liberal; OS-thread count bounded only after measurement;
  local inference likely process-isolated or separately budgeted.
- **2026-12-06** — Added AQ-11: alternate-screen immediate-mode TUI vs. inline
  mode/native scrollback. Provisional position: stay on alternate screen for
  iteration 1; preserve app-owned scrollback for AI context and memory.
- **2026-12-06** — Moved model-role thinking (predict/fast/big) to
  `plan/ai-model-thinking.md`; the architecture AQ list stays focused on
  decisions blocking current work.
- **2026-12-06** — Deferred AQ-2, AQ-5, AQ-7, AQ-8, and AQ-10 beyond v0.1.0.
  Active register is now AQ-1, AQ-3, AQ-4, AQ-6, AQ-9, and AQ-11.
- **2026-12-06** — AQ-11 revised after pi/oh-my-pi research: main screen with
  native scrollback and a live dock, custom crossterm renderer, ratatui not
  primary. Detailed research moved to `plan/architecture.md`; renderer crate
  scaffolded at `crates/halbarad-renderer`.
