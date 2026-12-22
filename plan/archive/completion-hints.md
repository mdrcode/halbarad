# Completion Hints

**Status:** archived; input core, model/shell wiring, script plumbing, and MUME
room-exit state/hints implemented; script-derived state invalidation is
deferred to B-102 and further MUD extraction remains future work
**Last updated:** 2026-12-22
**Related:** `plan/archive/input-completion.md`, `plan/archive/scripting-design-v1.md`,
`plan/archive/session-lifecycle.md`, `plan/architecture.md`,
`plan/backlog.md` B-102
**Code:** `crates/halbarad-input`, `crates/halbarad-shell`,
`crates/halbarad-engine`, `crates/halbarad-script`,
`crates/halbarad-supervisor`

## Goal

Allow MUD-specific client/script logic to contribute temporary completion hints
on the fly, without adding them to the learned completion corpus.

Examples:

- a door name (`hiddensla`) while the player is in the room containing it;
- a command-scoped token that is only useful after `open`, `close`, `lock`, or
  `unlock`;
- room occupants or item names that should be suggested while present and
  forgotten after leaving.

Extraction and MUD-specific rules stay in scripts. The input crate owns the
generic completion semantics, and the learned corpus remains the long-term
source of truth.

## Non-goals for v1

- no persistent completion database or user-state schema changes;
- no MUD-specific parsing in `halbarad-input`;
- no TTL or wall-clock expiration of completion entries;
- no per-keystroke Lua completion provider;
- no general command grammar or scope expression language;
- no fuzzy/whole-line completion changes;
- no change to persisted history or recall.

## Core model

Model completion hints as a session-scoped overlay supplied with each
completion request, separate from `Completer`'s learned words and sequences:

```rust
pub enum CompletionScope {
    /// Available in every input fragment.
    Any,
    /// Available only when the current fragment's command word matches one of
    /// these values (case-insensitive). Scripts supply aliases explicitly.
    Commands(Vec<String>),
}

pub struct CompletionHint {
    /// Single lexical token used as the replacement for the current token.
    pub text: String,
    pub scope: CompletionScope,
}
```

`CompletionRequest` gains a hints slice:

```rust
pub struct CompletionRequest<'a> {
    pub text: &'a str,
    pub cursor: usize,
    pub syntax: &'a InputSyntax,
    pub limit: usize,
    pub hints: &'a [CompletionHint],
}
```

`Completer::complete` filters and merges hints with learned candidates. It does
not mutate learned stores. `Completer::reset`, `learn_input`, `learn_history`,
and configuration reloads continue to affect only the learned corpus.

`CompletionRequest.hints` is a borrowed per-call query payload, not the owner
of the session snapshot. `InputModel` owns the latest snapshot and exposes a
replace operation on the input model itself (not on `Completer`):

```rust
impl InputModel {
    pub fn replace_hints(&mut self, entries: Vec<CompletionHint>);
}
```

Hints are ephemeral in v1: session-scoped, in-memory only, and never persisted.

`InputModel` is the right owner because it already owns the composer and active
completion state, and it constructs `CompletionRequest` internally from
`refresh_preview`, Tab completion, and Shift-Tab completion. `InputModel` passes
`&self.hints` in each request; the shell never constructs completion requests
directly. Keeping the snapshot in `InputModel` avoids threading the hints slice
through every preview and key-handling API while keeping the snapshot atomic
with the active `Completion` it affects.

When the snapshot changes, replacing it clears any active `Completion` so the
composer cannot keep a stale candidate range or ghost preview from the previous
room. The shell refreshes the preview after applying the replacement. If the
incoming ordered snapshot equals the current one, `replace_hints` is a no-op
and preserves any active completion/carousel selection.

Hint `text` is expected to be a single lexical token. Empty hints are ignored;
spellings are preserved verbatim. Entries containing whitespace or compound
delimiters are ignored with a warning rather than being interpreted as
multi-token replacements (see validation below).

## Scope and matching semantics

Scope matching uses the existing `InputSyntax` word/fragment model:

- Only the current compound fragment is considered, so `look; open h` scopes
  against `open`, not `look`.
- `CompletionScope::Commands(words)` matches when the current fragment's first
  word is present in `words`, compared case-insensitively. That command word
  must be a completed preceding word; when the cursor is still in the first
  word of the fragment, scoped entries are unavailable.
- A command scope applies to all subsequent argument words in that fragment.
  For example, `open hiddensla` and `open hidden` can both receive the door
  token when `open` is in scope.
- Scripts supply command aliases explicitly (for example `op` alongside
  `open`). No implicit MUD abbreviation matching is added to the input crate.
- `CompletionScope::Any` entries are eligible in every fragment.
- Matching against the current partial token remains normal prefix completion;
  scope filtering happens before prefix/result limiting.
- Hints also participate in trailing-space next-word completion:
  after `open `, scoped entries can be returned with an empty replacement range
  at the cursor. Existing ghost threshold configuration still applies.

Multi-word command scopes or richer preceding-word predicates are deferred. If
needed later, represent them as additional data recognized by the completion
layer rather than importing a MUD command parser into `halbarad-input`.

## Merging and ranking

Hint candidates reuse the normal `CompletionCandidate` representation:

- Filter hints by scope and prefix; combine with learned candidates.
- Normalize/dedupe by the existing case-folded word key across both sources. If
  a hint and a learned entry collide, keep the hint spelling and rank it as a
  hint candidate.
- If the same hint text arrives with multiple scopes, combine their scopes
  before filtering; preserve the first spelling and relative caller order for
  deterministic output.
- Rank matching hint candidates ahead of learned candidates for the same
  request. Within hints, preserve caller order for v1.
- Apply the request `limit` to the combined result after dedupe.

No separate UI path is required: hint candidates use the same ghost preview,
first-Tab accept, carousel, cycling, and Escape behavior as learned candidates.

## Ownership and lifecycle

Use replace-all snapshots instead of registration plus expiry:

- The MUD script computes the current token set on room entry or relevant
  room/GMCP/output updates and pushes a complete replacement. An empty
  replacement clears the snapshot.
- On room exit or unknown room state, the script pushes an empty or replacement
  snapshot. No TTL timer is involved.
- The shell clears the snapshot on session reset/disconnect (`reset_session`).
  Clearing on script reload/reset or `/config`-driven script-set replacement is
  deferred to B-102 (host-owned script-derived state); see Open decisions and
  notes.
- Completion configuration reloads may reset the learned corpus, but preserve
  the current hint snapshot because it belongs to the live session/room.
- Hints are one atomic global snapshot for v1: the most recent `replace_hints`
  call wins. Per-source aggregation is deferred.

## Script and action boundary

MUD-specific extraction stays in scripts. Add one action path from script to
shell:

1. Script API emits a completion hint snapshot, for example conceptually:

   ```lua
   completions.replace_hints({
     { text = "hiddensla", commands = { "open", "close", "lock", "unlock" } },
     { text = "Ithilien", commands = {} },
   })
   ```

   `replace_hints({})` clears it. Command aliases are explicit: for example
   `{ text = "stonedoor", commands = { "o", "op", "ope", "open" } }` works
   because each accepted command spelling is listed; there is no implicit
   abbreviation expansion. Exact Lua API naming follows the scripting design.

   Validation decisions:
   - A malformed Lua payload raises a script error through the existing host
     error path (reported as `ScriptAction::Error`; the host continues rather
     than panicking).
   - Entries containing whitespace are ignored with a `tracing::warn!` log.
   - Entries containing the active compound delimiter are ignored with a
     `tracing::warn!` at the shell/model boundary where `InputSyntax` is
     available.

2. `ScriptAction` carries the plain owned snapshot data to `EngineAction`.
3. The supervisor maps it to a new `ShellAction` replacement variant.
   `halbarad-shell` already depends on `halbarad-input`, so the shell action can
   carry the input-layer types directly.
4. `ShellState::apply` updates `InputModel` and refreshes completion previews.

The engine does not currently depend on `halbarad-input`. Its action carries a
small mirrored owned payload (hint text and command scopes) rather than
gaining a new crate dependency; the supervisor performs the conversion,
matching the existing action-boundary pattern.

## Learning interaction

Injection itself must never call `learn_word`, `learn_input`, or history
recording. The hint layer is in-memory only and is never persisted.

However, normal submission still learns submitted words: `record_history`
flows through `Completer::learn_input_inner`, and persisted history is learned
again on startup. Therefore:

- **Offered but unused tokens** do not pollute the learned corpus.
- **Tokens the player actually submits** (`open hiddensla`) enter the learned
  corpus through normal history learning.

This is the intended v1 semantic: offering a room token as a hint is ephemeral;
actual use is meaningful evidence and follows existing history/completion
behavior. It also lets a player pick up a token from one ephemeral context by
using it, then carry that token into future contexts as learned vocabulary.
If strict "never learn even after use" semantics are required later, they must
explicitly address both live submit learning and persisted-history re-learning;
that is out of scope for this plan.

## Alternatives considered

- **Put hints inside `Completer`'s learned stores with a transient flag:**
  rejected. It entangles reset, history reload, memory accounting, and possible
  persistence with session state, and makes corpus pollution easy.
- **Shell-owned snapshot passed into every completion call:** rejected.
  `InputModel` constructs completion requests internally for preview refresh,
  Tab, and Shift-Tab; passing context through all of those APIs would scatter
  session completion state outside the state machine that invalidates active
  completions.
- **TTL-based expiration:** rejected. Room/script transitions are explicit and
  deterministic; clocks introduce races and flaky completions.
- **Pull-style Lua `on_complete` provider:** rejected for v1. It invokes script
  code on every keystroke, complicates determinism and latency, and is
  unnecessary when room state already changes on discrete server events. A
  provider seam can be added later if dynamic lookups become necessary.
- **Command parsing inside the input crate:** rejected. The input crate only
  matches generic command-word scopes; scripts own MUD command vocabulary and
  aliases.

## Open decisions and notes

- **Script-derived state invalidation (deferred to B-102):** session reset and
  disconnect clear the snapshot, but clearing when scripts reload, reset, or
  `/config` replaces the script set is deferred until it becomes a user-visible
  issue or script-derived shell state grows. Preferred approach: host/generation
  ownership with effective snapshots through the existing action path, not
  per-command supervisor clears.
- **Hint priority tiers (deferred note):** v1 ranks matching hints ahead of
  learned candidates and preserves caller order within hints. Revisit an explicit
  priority field only if distinct hint classes later need relative ordering.
- **Per-source aggregation (deferred note):** v1 uses one atomic global snapshot
  with last-writer-wins; revisit if multiple scripts need independent ownership.

## Implementation slices

1. **Input completion** — implemented
   - Add `CompletionScope` and `CompletionHint` types and the `hints` field on
     `CompletionRequest`.
   - Filter/merge/dedupe hints in `Completer::complete`, including scoped
     matching, unscoped entries, trailing-space completion, and combined
     limiting.
   - Cover prefix matches, scope allowed/disallowed, compound delimiter
     boundaries, command still being typed, trailing space, dedupe with corpus,
     multiple scopes for one token, explicit command aliases, case preservation,
     and limit behavior.

2. **Input model and shell** — implemented
   - Add `replace_hints` with equality no-op and active-completion invalidation
     only when changed.
   - Add the shell replacement action, apply it to the model, refresh previews,
     validate compound-delimiter entries with a warning, and clear on
     `reset_session`.
   - Cover snapshot replacement, identical-snapshot preservation, clearing,
     stale completion invalidation, and preservation across completion corpus
     reload.

3. **Engine/supervisor/script plumbing** — implemented
   - Add script/engine/shell action variants and mapping.
   - Expose the script hint setter and clear operation with malformed-payload
     error handling and whitespace validation.
   - Cover snapshot conversion and empty clear; reload/reset/`/config` clearing
     is deferred to B-102.

4. **MUD profile integration** — door-name integration implemented; further
   extraction future
   - MUME `exits.luau` owns visible room exit state from `Room.Info` and
     `Room.UpdateExits`, parses MMapper hidden-door suffixes on exit summary and
     detailed listing lines, publishes `mume_exits_api.door_names()` and
     `mume_exits_api.on_change`, and preserves state across `/scripts reload`.
   - MUME `completion_hints.luau` consumes `mume_exits_api` and publishes door
     name hints scoped to the accepted door-action command prefixes
     (`o`/`op`/`ope`/`open`, `c`/`cl`/`clo`/`clos`/`close`, `p`/`pi`/`pic`/`pick`,
     `un`/`unl`/`unlo`/`unloc`/`unlock`).
   - Further profile-side extraction for room tokens and command scopes remains
     open; extraction stays per-MUD.
