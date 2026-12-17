# Input Completion

**Status:** implemented policy
**Last updated:** 2026-12-16
**Related:** `plan/backlog.md` B-036, `plan/seams.md`
**Code:** `crates/halbarad-input/src/completion.rs`,
`crates/halbarad-input/src/model.rs`,
`crates/halbarad-shell/src/state/input.rs`,
`crates/halbarad-shell/src/state.rs`,
`crates/halbarad-shell/src/chrome.rs`

## Purpose

Define the behavior of token completion in the composer: when candidates are
collected, when the carousel appears, how Tab and Escape behave, and how
completion interacts with history.

## Token

- Completion operates on the whitespace-delimited token under the cursor.
- The cursor may be inside the token; the whole token is replaced.
- The input prefix may be one grapheme.
- Empty and whitespace-only tokens never complete.
- Matching is case-insensitive.
- Exact token matches are excluded, case-insensitively.
- Candidate spelling is preserved when inserted.

## Candidate set

Sources, in order:

1. Local command names.
2. Whitespace-separated words from submitted history.

Rules:

- Candidates must be at least 3 graphemes.
- Candidates must start with the current token, case-insensitively.
- Duplicates are removed case-insensitively.
- The current token is excluded.
- The result is capped at 8 candidates.
- Commands can consume all slots, hiding history candidates.
- No fuzzy matching, sorting, quoting, or multi-word completion.

## Triggering

### Tab

Priority:

1. Composer empty: recall previous history entry.
2. Completion active: cycle candidates.
3. History navigation active: continue history.
4. Otherwise: start completion.

Tab never falls back to history for a non-empty composer outside active
history navigation.

### Automatic preview

The carousel previews automatically when:

- the current token is at least `completion_preview_chars` graphemes
  (default 4),
- at least one candidate exists,
- the composer is not in secret or character mode,
- history navigation is not active,
- the token has not been dismissed with Escape.

Preview does not modify the composer. Tab accepts the first candidate or
cycles. Setting `completion_preview_chars = 0` disables preview.

## First Tab and cycling

When completion starts without an active preview:

- One candidate: insert it.
- Multiple candidates: extend to the longest common prefix if it is longer than
  the token; otherwise show the carousel without changing the token.
- Subsequent Tabs cycle candidates.

When a preview is already visible, the first Tab accepts the selected candidate.

## History interaction

- Tab uses history on an empty composer or while history navigation is active.
- Editing, cursor movement, paste, secret mode, and character mode reset
  history navigation.
- Editing a recalled entry therefore cannot make Tab jump back into history.
- Submitted lines, not completion results, populate history.

## Escape

Precedence:

1. Completion active: restore the original token and suppress auto-preview for
   that token until it changes.
2. Secret input: cancel secret mode.
3. Selection active: clear selection.
4. Otherwise: clear the composer.

## Invalidation

Completion is cleared on every input action except Tab and Escape. Auto-preview
is recomputed after edits, cursor movement, and paste, not on every render.
Blank or whitespace-only input clears stale completion.

## UI

- Candidates render right-aligned in the top chrome.
- The selected candidate is underlined.
- No extra dock row is reserved.
- Secret and character modes do not complete.

## Tests

- Candidate tokenization, prefix matching, case-insensitive dedupe, common
  prefix, cycling, cancellation, and byte ranges.
- Empty-line, whitespace-only, stale-completion, and history-fallback policy.
- Auto-preview threshold, suppression until token change, and mode gating.
- PTY coverage for common-prefix/cycle/Escape and auto-preview.

## Open test gaps

No confirmed completion bugs from the current audit. The remaining risk is
mostly missing coverage, with one Unicode correctness edge.

### Test coverage gaps

- Preview suppression through real key sequences: Escape, backspace, retype,
  and cursor movement within and across tokens.
- Preview plus history navigation: recall, edit, preview, then Tab.
- Preview after paste.
- Carousel removal/repaint after Escape, submit, and token shrink.
- Secret and character modes through the PTY path, not just direct flag setup.
- History reset after every editing action: backspace, delete, word deletes,
  undo/redo, paste, and cursor movement.

### Product/UX gaps

- Commands are collected before history and the candidate cap is 8, so commands
  can crowd out history completions. This is intentional but untested as a
  product policy.
- No fuzzy matching, sorting, quoting, or multi-word completion.

### Potential correctness risk

- Unicode case-insensitive matching and common-prefix casing. `to_lowercase`
  can change character counts, and the common-prefix path needs explicit
  coverage for non-ASCII candidates and cursor placement.
