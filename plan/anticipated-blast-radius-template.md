# Anticipated Blast Radius Template

**Purpose:** describe the expected shape of a change before implementation:
which files move, which interfaces change, what stays untouched, and what is
explicitly deferred.

Use this for work items that cross more than one file or crate. It is a planning
artifact, not a design document and not an implementation log.

## Prompt

Copy this when asking for an anticipated blast radius:

```text
For work item <ID> — <title>, produce an anticipated blast radius.

Include:
- scope and assumptions
- expected file diff with rough LOC
- explicitly untouched files/crates
- new or changed interfaces
- code shape
- tests
- docs
- deferred / out of scope
- risks or open decisions
- bottom line

Keep it concrete and file-based. Do not write implementation code.
```

## Template

### <ID> — <Title>

#### Scope and assumptions

- What this item includes.
- What it deliberately does not include.
- Any dependency or sequencing assumption.

#### Expected file diff

| File | Change | Rough LOC |
|---|---|---:|
| `path/to/new_file.rs` | New responsibility | +N |
| `path/to/existing.rs` | Small integration change | +N / −N |
| `path/to/test.rs` | Coverage | +N |
| `path/to/doc.md` | Documentation | +N / −N |

Total: roughly **N lines**, mostly new/changed code.

#### Explicitly untouched

- `crate-or-path/**` — why it stays untouched.
- `migrations` — no schema change.
- `public API` — no signature change.

#### New or changed interfaces

```rust
pub struct Example;
pub trait ExamplePort {
    fn apply(&mut self, event: Event);
}
```

- New type: purpose and ownership.
- Changed method: old shape, new shape, why.
- No change: public interfaces that remain stable.

#### Code shape

- New module responsibilities.
- Dispatch or integration point.
- Data flow through the change.
- Error handling and exit behavior.

#### Tests

- Unit tests for new logic.
- Integration tests for the user-visible path.
- Edge cases named by the request.
- Explicitly not testing unrelated surfaces.

#### Docs

- Plan/backlog updates.
- Runbook or CLI examples.
- Schema or API documentation.

#### Deferred / out of scope

- Follow-up items with IDs.
- Features intentionally postponed.
- Related work that belongs to another backlog item.

#### Risks or open decisions

- Ambiguities that could change the diff.
- Performance or compatibility risks.
- Recommended defaults.

#### Bottom line

One short paragraph: what this change does, what it does not do, and why the
blast radius is acceptable.

## Worked example: B-047 headless logical replay (initial scope)

This example is retained as a historical planning artifact; B-047 later added
the `simulate` engine state/actions mode.

### Scope

Read-only replay of a stored logical session: list sessions, load events, emit a
canonical transcript, event/JSON stream, or engine state/actions. No TUI, no raw
wire replay, no schema changes.

### Expected file diff

| File | Change | Rough LOC |
|---|---|---:|
| `crates/halbarad-diagnostics/src/read.rs` | Read-only session store and queries | +180 |
| `crates/halbarad-diagnostics/src/lib.rs` | Export read API | +6 |
| `src/diagnostics.rs` | CLI, transcript projection, event formatting | +300 |
| `src/main.rs` | `halbarad diagnostics` subcommand dispatch | +12 / −2 |
| `Cargo.toml` | Root `serde_json` dependency | +1 |
| `tests/diagnostics.rs` | CLI and transcript coverage | +180 |
| `plan/diagnostics.md` | Replay semantics and examples | +40 |
| `plan/backlog.md` | Status updates | +2 / −2 |

### Explicitly untouched

- `crates/halbarad-connection/**`
- `crates/halbarad-telnet/**`
- `crates/halbarad-engine/**`
- `crates/halbarad-shell/**`
- diagnostics migrations, entities, writer, journal
- no new tables, no schema changes

### Interfaces

```rust
pub struct SessionStore { /* read-only DB */ }

pub struct SessionSummary {
    pub uuid: String,
    pub endpoint: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub end_reason: Option<String>,
    pub event_count: u64,
}

pub struct ReplaySession {
    pub session: sessions::Model,
    pub events: Vec<protocol_logical::Model>,
}

impl SessionStore {
    pub async fn open_default() -> anyhow::Result<Self>;
    pub async fn open_read_only(path_or_url: &str) -> anyhow::Result<Self>;
    pub async fn list_sessions(&self, limit: usize) -> anyhow::Result<Vec<SessionSummary>>;
    pub async fn load_session(&self, uuid: &str) -> anyhow::Result<Option<ReplaySession>>;
}
```

### Code shape

```text
SQLite (mode=ro)
  → SessionStore
  → ReplaySession
  → transcript via ServerOutputBuffer
  → event/JSON formatter
  → stdout
```

`main.rs` dispatches `halbarad diagnostics ...` before treating the first argument
as an endpoint.

### Deferred

- B-055 TUI playback
- B-045 raw wire replay
- canonical `--compare` tooling
- terminal geometry
