# Transcript Annotations

**Status:** implemented (2026-12-31)
**Last updated:** 2026-12-31
**Related:** `plan/archive/transcript.md`, `plan/archive/scripting-output-mutation.md`,
`plan/play-logs.md`, `plan/script-runtime.md`, `plan/backlog.md`,
`mume/scripts/trophy.luau`, `mume/scripts/room_id.luau`

## Goal

Give every `TranscriptLine` zero or more `Annotation`s. An annotation carries
logical data about the line and, optionally, an abstract presentation hint.
Annotations are not a second transcript or a wire-protocol feature: they are
structured metadata attached to committed play-history lines.

The motivating example is kill XP. Before annotations, the XP-per-kill script
mutated the death line with `out:append(" [12k xp]")`, making XP recoverable
only by parsing display text. The trophy script now uses a `mume.trophy`
annotation instead: the line keeps its logical text and carries structured XP
data alongside an optional `callout` hint.

## Non-goals

- Do not change the telnet/wire protocol or `ServerLine` transport events.
- Do not let scripts execute arbitrary renderer code or define new physical
  renderers.
- Do not put presentation output into `TranscriptLine.text()`.
- Do not annotate live prompts, stream partials, or secret input.
- Do not annotate script/output, banner, or client-notice lines; server-line
  trigger mutations and ambient context annotations are the producers.
- Do not make diagnostics' raw protocol journal annotation-aware in v1.

## Annotation model

`Annotation` lives beside `TranscriptLine` in `halbarad-transcript` (for
example, an `annotation.rs` module re-exported at the crate root). The
transcript crate remains a dependency leaf.

```rust
pub struct Annotation {
    pub kind: String,
    pub text: Option<String>,
    pub value: Option<AnnotationValue>,
    pub render: Option<AnnotationRender>,
}

pub struct AnnotationRender {
    pub format: String,
    pub text: Option<String>,
    pub value: Option<AnnotationValue>,
}
```

Rules:

- `kind` is required and non-empty. It is a free-form open string; scripts choose
  the vocabulary. Use a namespace-like convention such as `mume.trophy` to
  avoid accidental collisions, but do not enforce a closed variant set.
- `text`, `value`, and `render` are optional. Only `kind` is required.
- When `render` is present, `format` is required and non-empty. An absent or
  empty render payload is normalized to `None` at the script/JSON boundary.
- `annotation.render` absent/empty means the renderer does nothing.
- An unrecognized `annotation.render.format` means the renderer does nothing.
  There is no fallback rendering path to `render.text`, `render.value`, or the
  semantic annotation fields.
- A recognized render format owns the exact physical consequence. The format
  may read `render.text`, `render.value`, `annotation.text`, `annotation.value`,
  or ignore them as it sees fit.
- Annotations are read-only once attached to a committed `TranscriptLine`.
  Rendering must be pure and must not mutate or consume annotations, so resize,
  replay, and re-render are safe.
- `TranscriptLine` gains an annotations collection that defaults to empty.
  Existing construction paths keep producing annotation-free lines.

### Value representation

`AnnotationValue` is a general serde-free enum:

```rust
pub enum AnnotationValue {
    Number(/* exact number representation */),
    String(String),
    Bool(bool),
    Null,
}
```

The transcript crate stays free of `serde`/`serde_json` dependencies.
`Number` must preserve exact integer values such as XP; do not store all numbers
as `f64`. The exact Rust representation of the number variant is an
implementation detail of the transcript model.

### XP example

```json
{
  "kind": "mume.trophy",
  "text": "Mithnaur the Dragon",
  "value": 12000,
  "render": {
    "format": "callout",
    "text": "12k XP"
  }
}
```

The base transcript line remains the server's death line; the callout is
renderer output.

## Render contract

```text
render(annotation):
    render = annotation.render
    if render is absent/empty: no-op
    format = renderer.formats.get(render.format)
    if format is unknown: no-op
    else: format.render(annotation, render)
```

For recognized formats that display text (initially `callout`), resolve the
display text in this order, treating absent and empty strings as unavailable:

1. `render.text`
2. `annotation.text`
3. `annotation.kind`

### `callout`

The first recognized format is `callout`.

- Right-align its resolved text at the terminal edge on the line's final
  wrapped row (the trailing/partial row after wrapping).
- Initial physical presentation is four whitespace columns followed by the
  resolved text in square brackets:

  ```text
      [you are bashed!]
  ```

- The four-column bumper is part of the callout's reserved span.
- If the final wrapped row does not have enough columns for the bumper and
  callout, the callout wins: clip/truncate the final row's base text so the
  bumper and callout still render at the right edge.
- `callout` initially renders resolved text only; `render.value` remains
  available for future formats.

- If multiple recognized `callout` annotations appear on one line, the last one
  in annotation order wins; earlier callouts are ignored.
- If a callout is wider than the terminal row (display width including the
  four-column bumper and brackets), omit it entirely and log a `tracing::warn!`
  warning to the diagnostics log. Do not clip an oversized callout.

## Ownership and data flow

| Layer | Responsibility |
|---|---|
| `halbarad-transcript` | Owns `Annotation`, `AnnotationRender`, value type, and `TranscriptLine` annotations. `text()` remains stored logical/base line text. |
| `halbarad-script` | Parses Luau annotation tables from line mutations and ambient context annotations; tracks ambient annotations by `kind` and script generation. |
| `halbarad-engine` / supervisor | Carry annotations alongside server lines and propagate ambient context-annotation actions to the shell; protocol wire types stay annotation-free. |
| `halbarad-shell` | Commits annotations onto the resulting `TranscriptLine`; attaches ambient context annotations to non-blank `ServerOutput` and `UserInput` lines; does not materialize callout text into the line. |
| `halbarad-tui` renderer | Owns the format registry and all physical presentation, including wrapping and callout placement. |
| `halbarad-play-logs` | Serializes annotations with `TranscriptLine` records; does not write rendered callout output as line text. |

Expected path:

```text
server line
  -> ScriptedEngine trigger snapshot
  -> LineMutation.annotations
  -> EngineAction server-line transport
  -> supervisor / ShellAction
  -> TranscriptLine.annotations + Transcript commit
  -> renderer (presentation) and play-log observer (structured record)
```

`halbarad-protocol::ServerLine` stays the raw prompt-buffer/server line type.
The pre-commit action path needs an annotation-carrying wrapper or fields on the
engine/shell action types. Since `halbarad-transcript` is a leaf crate, adding
it as a dependency of the engine/script layers is acyclic; do not duplicate the
annotation type in each crate.

## Script API

Add an annotation mutation to line triggers:

```lua
out:annotate({
    kind = "mume.trophy",
    text = victim,
    value = xp,
    render = { format = "callout", text = xp_text },
})
```

- Like other line mutation methods, `out:annotate` returns `false` and warns on
  prompts instead of mutating them.
- `out:annotate` is limited to non-prompt server-line trigger mutations;
  `print`/script-output and engine-output lines are not annotatable through
  `out`. Ambient context annotations use `context.annotate` (below).
- Annotations are orthogonal to text mutations, not minor mutations:
  - `gag` is absorbing and drops the line and all its annotations.
  - `rewrite` replaces only the text; annotations attached by the mutation are
    retained.
  - Multiple annotations accumulate in trigger/insertion order.
- The existing `LineMutation`/`LineOutcome` early-return path for `rewrite` must
  not discard annotations; propagate annotations independently of text
  materialization.
- `kind` is required. Invalid annotation tables fail at the script boundary with
  a clear error; an empty `render` table normalizes to no render payload.
- Scripts can continue using `out:append` for ordinary text presentation.

Ambient context annotations are published with `context.annotate({...})` and
`context.clear_annotation(kind)`. They are keyed by `kind`, attach to non-blank
committed `ServerOutput` and `UserInput` lines before line-specific trigger
annotations, and never trigger user-context resets. Visually blank lines
(empty after stripping ANSI/OSC and trimming whitespace) are still committed
without ambient annotations; explicit line-specific annotations remain.
Context keys (`context.set_character` / `context.clear_character`) remain
scope identity and reset scoped user state.

### XP-per-kill migration

Replace the XP suffix append in `mume/scripts/trophy.luau` with a
`mume.trophy` annotation:

- `kind`: `mume.trophy`
- `text`: victim name
- `value`: numeric XP delta when known; omit when unknown
- `render.format`: `callout`
- `render.text`: the script's formatted XP label, e.g. `12k XP` (or `? XP` when
  no delta is known)

The death line itself is no longer mutated with `[12k xp]`; the callout displays
the XP on the final rendered row. The `kills` listing can remain plain text or
later consume structured annotations.

## Persistence and observability

- Play logs preserve annotations as structured JSONL data. Serialization is an
  `annotations` array on a transcript record, omitted when empty, so
  annotation-free logs retain their existing shape.
- The rendered callout is not part of the play-log record's line text; readers
  can choose how to display it.
- Diagnostics `show` remains the raw protocol journal in v1. Script-created
  annotations are not wire data and do not automatically appear there unless a
  separate recording mechanism is added later.
- Existing `TranscriptLine` serialization and readers must remain able to load
  records without an `annotations` field.

## Implementation slices

1. **Transcript model** — add `Annotation` types and `TranscriptLine`
   annotations/default accessors in `halbarad-transcript`; keep the crate a
   std-only leaf.
2. **Mutation and transport** — add `out:annotate`, carry annotations through
   `LineMutation`/`LineOutcome`, engine actions, supervisor, and shell commit;
   keep annotations orthogonal to `gag`/`rewrite`, reject prompt mutations, and
   accumulate annotations in trigger order.
3. **Renderer** — make wrapping annotation-aware; implement `callout` with the
   exact no-op/fallback/collision/last-wins/oversized-warning rules; preserve
   annotations through replay and resize.
4. **XP script** — migrate `mume/scripts/trophy.luau` to `mume.trophy`
   and update its expected output.
5. **Play logs** — serialize annotations in MUD JSONL and cover old records
   without annotations.
6. **Ambient context annotations** — add `context.annotate` /
   `context.clear_annotation`, per-kind generation-owned host tracking, shell
   attachment to non-blank `ServerOutput` and `UserInput`, and migrate
   `mume.room_id`.

## Test coverage

- Annotation construction: kind required, optional fields, general value
  variants, render normalization, annotation-free line defaults.
- Renderer no-op matrix: no render, empty render, unknown format.
- Text fallback order for `callout`: `render.text` -> `annotation.text` ->
  `annotation.kind`, including empty-string handling.
- Callout layout: right alignment on an unwrapped line; attachment to the final
  wrapped row; four-space bumper; base-row clipping when the callout collides.
- Multiple callouts: the last recognized callout wins.
- Oversized callout: omitted without clipping, with the warning path exercised.
- Replay/resize: annotation presentation is recomputed from retained lines;
  retained annotations are unchanged.
- Script path: annotations accumulate in trigger order on server lines; prompt
  mutations are rejected; gag drops the line and annotations; rewrite retains
  annotations; script-output lines cannot be annotated in v1.
- Ambient context annotations: set/clear by kind; attach to server output and
  user input before trigger annotations; reload/rollback/disconnect/VM-reset
  lifecycle preserves ownership and clears correctly.
- XP script: known and unknown XP produce the expected annotation and callout.
- Play logs: annotations round-trip; annotation-free records omit the field and
  retain their shape.
