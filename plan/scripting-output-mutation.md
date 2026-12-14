# Scripting: Output Mutation

**Status:** implemented (v1); limits pending
**Last updated:** 2026-12-13
**Related:** `scripting-design-v1.md`, `scripting-semantics-research.md`,
`session-lifecycle.md`, `../crates/halbarad-script`, `../crates/halbarad-shell`
**Backlog:** B-063

## Implementation notes (v1)

- Trigger matching sees plain visible text; SGR and other escapes are excluded.
- `StyledLine` parses ANSI at the script boundary into grapheme cells. Mutated
  lines are serialized back to ANSI from those cells, so non-SGR escapes and
  control bytes are dropped on mutated lines. Unchanged lines keep their
  original text.
- `out:style` applies to the whole line. `out:style_match` applies to the first
  literal or regex match; glob triggers return `false`.
- Prompt mutation methods warn and return `false`; prompt mutations are
  discarded.
- Mutated text flows through the existing `Print` / `ServerLine` actions. The
  transcript log records post-mutation text; diagnostics record the raw line.

## Goal

Let a Luau trigger mutate the server line that caused it:

- suppress it;
- replace it with a full styled rewrite;
- append one or more suffixes;
- apply styles to the original text.

The model follows BlightMud: triggers match the original line, all triggers
run, and mutations are attached to the line rather than rewriting the event
stream.

## Decisions

1. **Original-line matching.** Every trigger matches the line as received.
   Mutations never change the text later triggers match.
2. **All triggers run.** All enabled matches for a line are snapshotted and run
   in registration order. A trigger created during the line starts on the next
   line.
3. **Major mutations:** `gag` and `rewrite`.
   - `gag` is absorbing. Once gagged, the line is never displayed, even if a
     later trigger rewrites it.
   - `rewrite` is last-writer-wins.
   - If a major mutation is present, all minor mutations are ignored.
4. **Minor mutations:** `append` and `style`.
   - Appends accumulate in trigger order.
   - Style spans accumulate in trigger order; later styles win per attribute
     over overlapping ranges.
5. **Style before suffix.** Style mutations apply to the original text first.
   Suffixes are then appended in trigger order, inserted before the end-of-line
   styling so they inherit the line's effective tail style. A suffix may carry
   its own embedded style, which overrides the inherited attributes it sets.
6. **Rewrite is full.** A rewrite replaces the entire line and may contain its
   own embedded style. It is not composed with appends or style spans.
7. **Prompts are out of scope.** Prompt events carry `is_prompt = true`. V1
   allows zero mutations on prompts. Prompt matching, readiness, and rendering
   stay on the existing path. Revisit later.
8. **Logs show what the user sees.** User-facing transcript, scrollback, and
   log use the materialized line after mutation. Diagnostics remains the raw
   protocol journal of the original line.

## Materialization

```text
original StyledLine
  -> trigger snapshot (all matches against original text)
  -> LineMutation { gag, rewrite, appends, styles }
  -> if is_prompt: discard mutations
  -> if gag: drop
  -> else if rewrite: use rewrite as the final StyledLine
  -> else:
       apply style spans to original text
       append suffixes in order, inheriting the current tail style
  -> transcript / scrollback / renderer
```

Consequences:

- A rewrite ignores all appends and style spans.
- A gag hides a rewrite, appends, and styles.
- Multiple rewrites: last one wins.
- Multiple appends: all apply, in trigger order.
- Multiple styles: all apply; overlap is resolved per attribute, last writer
  wins.

## Style and suffix ordering

Style mutations apply first, to the original line's visible text.

For each suffix in trigger order:

1. Start with the current line's **tail style** — the effective style at the end
   of the text so far.
2. Append the suffix text with that style.
3. Apply any style runs embedded in the suffix, overriding inherited attributes
   it specifies.
4. The suffix's final style becomes the new tail style for the next suffix.

In an ANSI-rendered implementation this is equivalent to inserting the suffix
before the final SGR reset, so a pink line yields pink suffixes by default. A
suffix with its own SGR overrides only the attributes it sets.

## Line model

The mutation layer needs a self-contained line representation. It should hide
whether ANSI is used internally and be replaceable later without changing the
script API.

```text
StyledLine {
    text: String,
    runs: Vec<StyleRun>,
    is_prompt: bool,
}

StyleRun {
    start: usize,   // visible-character boundary
    end: usize,
    style: Style,
}

Style {
    fg: Option<Color>,
    bg: Option<Color>,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    reverse: bool,
}

StyledText {
    text: String,
    runs: Vec<StyleRun>,
}

LineMutation {
    gag: bool,
    rewrite: Option<StyledText>,
    appends: Vec<StyledText>,
    styles: Vec<StyleRun>,
}
```

Notes:

- `StyledLine` is the canonical display/mutation value. The connection or shell
  boundary converts the current `ServerLine` text into it.
- `StyledText` is used by rewrite and append. A plain string is valid; embedded
  SGR may be accepted and normalized into runs.
- Ranges are in visible-character boundaries, not raw ANSI bytes. The renderer
  maps them to terminal cells and handles wide characters.
- The existing `ServerOutputBuffer` already tracks per-cell style internally;
  this plan does not require exposing its `Cell` type.
- The public shape is intentionally small. If ANSI normalization or cell mapping
  needs to change, the script API and mutation semantics stay the same.

## Script API

Keep the existing callback signature compatible by adding a third argument:

```lua
trigger_literal("You are hungry", function(matches, line, out)
    out:append(" [HUNGRY]")
    out:style_match({ fg = "#ff69b4", bold = true })
end)
```

`line` remains the original text string. `out` is a `LineMutation` userdata.

Methods:

- `out:is_prompt()` — whether this line is a prompt.
- `out:gag()` — mark the line hidden.
- `out:replace(styled_text)` — full rewrite. Strings may contain embedded SGR.
- `out:append(styled_text)` — append a suffix. Plain text inherits the current
  tail style; embedded SGR overrides.
- `out:style(style)` — apply a style patch to the whole original line.
- `out:style_match(style)` — apply a style patch to this trigger's matched span.

`style` is a table with optional `fg`, `bg`, `bold`, `dim`, `italic`,
`underline`, and `reverse` fields.

For v1, range-based styling outside the whole line or the current match is out
of scope. It can be added as `out:style_range(...)` later without changing the
mutation model.

## Prompt policy

- Prompt events set `is_prompt = true`.
- Trigger matching still runs so scripts can send, notify, or observe prompts.
- Mutation methods on a prompt return `false` and log a script error; no
  mutation is applied.
- Prompt readiness and prompt-generation state are driven by the original
  prompt, never by the display line.
- V1 allows zero prompt mutations. Revisit only with a separate design.

## Logging and diagnostics

- User-facing transcript, scrollback, and log are materialized after mutation.
- A gagged line is absent from the user-facing log.
- A rewrite or append changes the logged text.
- Style affects the renderer; a plain log records the final text without style.
- Diagnostics continues to store the original protocol event. Script mutations
  are not written into the diagnostics payload in v1.
- If mutation auditing is needed later, add a separate script-mutation trace
  event; do not rewrite the protocol journal.

## Ordering and reentrancy

- All trigger matches are snapshotted before callbacks run.
- Callbacks run in registration order across loaded scripts.
- A trigger registered during a line starts on the next line.
- A trigger unloaded during a line may still have its snapshotted callback run;
  this preserves “all triggers always run.”
- Major last-writer order is the same registration order.
- Appends and style spans preserve registration order.
- No mutation re-feeds the line through triggers in v1.

## Edge cases

- **Gag then rewrite:** still hidden.
- **Rewrite then gag:** hidden.
- **Rewrite plus append/style:** append/style ignored.
- **Multiple appends:** all apply; each inherits the previous tail style.
- **Suffix with no style:** inherits the line's tail style.
- **Suffix with partial style:** overrides only the attributes it sets.
- **Overlapping style spans:** later span wins per attribute.
- **Rewrite with embedded SGR:** allowed; it is a full styled replacement.
- **Empty suffix:** no effect; still consumes trigger order for later suffixes.
- **Wide characters / OSC 8:** style ranges must align to visible-character
  boundaries; renderer owns cell mapping.
- **Prompt:** mutations are rejected; prompt state unaffected.

## Testing

Unit tests:

- gag is absorbing across later rewrites;
- rewrite is last-writer and suppresses minors;
- appends accumulate in order;
- style spans apply before appends;
- suffix inherits tail style;
- suffix embedded style overrides inherited attributes;
- overlapping styles resolve last-writer per attribute;
- prompt mutations are rejected;
- rewrite with embedded style renders correctly;
- log text matches materialized text;
- diagnostics still records the original line.

PTY tests:

- trigger gag removes a line from the screen and scrollback;
- trigger rewrite shows replacement text and style;
- trigger append shows suffix with inherited style;
- style_match highlights only the matched span;
- prompt trigger cannot mutate the prompt;
- diagnostics/journal remains original.

## Implementation slices

1. [x] Add `StyledLine` / `StyledText` / `LineMutation` types at the
   script/shell boundary; keep current behavior.
2. [x] Add the third callback argument and prompt flag; mutation methods become
   no-ops until materialization exists.
3. [x] Materialize gag and rewrite; verify log and diagnostics behavior.
4. [x] Add append and style spans; verify style/suffix ordering.
5. [x] Add prompt mutation rejection and PTY coverage.
6. [ ] Add limits: maximum replacement length, suffix count, total suffix
   length, and style-span count.

The trigger matching loop does not need to change: it already matches all
triggers against the original line and runs them in registration order.

## Resolved questions

- Trigger matching uses plain visible text. The line model separates text and
  style; existing trigger tests already match plain text.
- `out:style` applies to the whole line; `out:style_match` applies to the
  matched span.
- Style runs are parsed from ANSI at the script boundary into cells. This is
  intentionally v1; revisit when the shell has a native style layer.
- Mutation metadata is not a separate diagnostics event in v1.
- Limits remain open. Add replacement length, suffix count, total suffix
  length, and style-span caps before treating scripts as untrusted input.
