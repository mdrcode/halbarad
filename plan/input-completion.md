# Input Completion

**Status:** implemented
**Last updated:** 2026-12-17
**Related:** `plan/backlog.md` B-036, `plan/architecture.md`,
`plan/session-lifecycle.md`, `plan/scripting-design-v1.md`,
`ecosystem/mudlet.md`, `ecosystem/tintin-plus-plus.md`,
`ecosystem/blightmud.md`, `ecosystem/powwow.md`
**Code:** `crates/halbarad-input`, `crates/halbarad-shell`

## Goal

Replace the current history-scanning token completion model with a stateful
completion model behind one `Completer` facade:

- learn new vocabulary explicitly (`learn_input`, `learn_history`, `learn_word`),
  rather than only scanning history at completion time;
- return **both line and word completions** as disjoint, independently ranked
  sets in one compound result;
- start with strict prefix -> suffix completion;
- match with Vim-style smart-case;
- score and rank word and line completions separately; scores are not compared
  across sets;
- keep the door open for user-scripted completers without putting Luau into the
  input crate.

## Ecosystem lessons

The detailed client notes live in `ecosystem/`.

- **Mudlet:** word completion from recent console output plus Lua-registered
  static word suggestions; no custom completion provider. Users repeatedly
  asked for contextual/hookable completion.
- **TinTin++:** hardcoded word sources (`#tab` list, scrollback, input history,
  dictionary); `#tab`/`#untab` add words; no programmatic provider or suggestion
  callback.
- **BlightMud:** Rust prefix-trie word completion plus `blight.on_complete`
  Lua callbacks that receive the whole prompt and may return full lines and
  optionally `lock` built-ins.
- **Powwow:** separate word and line completers (`&complete-word`,
  `&complete-line`), static/dynamic word lists, history-backed lines, and
  compile-time argument completers; no user-script provider.

Every client matches prefixes; none has general fuzzy word replacement. The
differentiators are composability, line-versus-word handling, and whether
scripts can contribute candidates. This design combines the first two and leaves
the third as a later extension.

## Non-goals for v1

- fuzzy, substring, subsequence, typo, or camel-case matching
- arbitrary mid-word replacement or multi-factor ranking/scoring engines beyond
  v1 recency scores
- quoting or shell-aware command parsing beyond simple word boundaries
- a persistent completion database or schema
- Luau/script-defined completers
- changing history recall/search semantics

## Core model

One public facade owns the learned state and returns a compound result:

```rust
pub struct CompletionCandidate {
    /// Byte range in the original request text to replace.
    pub range: Range<usize>,
    /// Full replacement text for that range (the candidate spelling/line).
    pub text: String,
    /// Higher is better; only comparable within the same ranked set.
    pub score: i64,
}

pub struct CompletionSet {
    /// Word candidates ranked by score, highest first.
    pub words: Vec<CompletionCandidate>,
    /// Line candidates ranked by score, highest first.
    pub lines: Vec<CompletionCandidate>,
}

pub struct CompletionRequest<'a> {
    pub text: &'a str,
    pub cursor: usize,
    pub syntax: &'a InputSyntax,
    /// Maximum candidates returned in each set.
    pub limit_per_set: usize,
}

impl Completer {
    pub fn new(config: CompletionConfig) -> Self;
    pub fn reset(&mut self);
    pub fn learn_input(&mut self, input_line: &str, syntax: &InputSyntax);
    pub fn learn_word(&mut self, word: &str);
    pub fn learn_history(
        &mut self,
        lines: impl IntoIterator<Item = String>,
        syntax: &InputSyntax,
    );
    pub fn complete(&self, request: CompletionRequest<'_>) -> CompletionSet;
}
```

`CompletionConfig` carries matching policy only: case mode and minimum word
length. Proposed defaults: smart-case and candidate words at least 3 graphemes.
Result count is caller-owned through `CompletionRequest::limit_per_set`, not
stored in config.

The facade internally composes a line completer and a word completer. Each
fills its own ranked set in `CompletionSet`; callers choose which set to
consume.

Kind is represented by set membership: `CompletionCandidate` deliberately has
no runtime `CompletionKind` tag. Adding one alongside `words`/`lines` creates
redundant state that can disagree with its bucket. If standalone
self-describing candidates become necessary (for example script adapters),
prefer distinct `WordCandidate`/`LineCandidate` types over a runtime tag that
must be kept in sync.

### Shared input syntax

`InputSyntax` is the single authority for compound-delimiter behavior in
`halbarad-input`:

```rust
pub struct InputSyntax { /* compound delimiter */ }

impl InputSyntax {
    pub fn new(compound_delimiter: char) -> Self;
    pub fn split_commands(&self, line: &str) -> Vec<String>;
    pub fn words<'a>(&self, line: &'a str) -> impl Iterator<Item = &'a str>;
    pub fn token_range(&self, text: &str, cursor: usize) -> Option<Range<usize>>;
}
```

Submission (`submit.rs`) and completion both consume an `InputSyntax` built
from the shell's one `ShellConfig.compound_delimiter`. The existing
`split_compound_input` logic moves behind or delegates to
`InputSyntax::split_commands`, and token boundary/word tokenization live beside
it. There is no `Completer::set_delimiter` and no delimiter copy cached inside
the completer.

A closure over `split_compound_input` is not enough: command splitting only
separates compound fragments (for example `"say hi"` stays one fragment), while
word completion also needs word tokenization and the token range under the
cursor. Sharing one typed syntax object covers all three without drift. Future
script completers consume candidates/request data, not delimiter policy.

If `compound_delimiter` config changes, the shell constructs a new
`InputSyntax`, calls `reset()`, re-seeds explicit words, and calls
`learn_history(...)` again; learned word tokens derived under the old syntax
must not silently survive.

## Learning semantics

- `reset()` clears all learned lines, words, and recency state; completion
  config remains unchanged. Callers that need preserved vocabulary re-seed it
  explicitly.
- `learn_input(line, syntax)` records a full submitted line for line completion
  and tokenizes it into lexical words via the shared syntax for word completion.
  Word extraction trims terminal sentence punctuation (`. , ! ? ; : …` and
  common full-width equivalents) plus matching quote/bracket wrappers, and drops
  tokens that become empty. Leading sigils and internal punctuation stay
  (`/quit`, `#alias`, `don't`, `foo-bar`, `a/b`, `2.gold`). Full lines remain
  verbatim.
- `learn_history(lines, syntax)` learns each non-empty line through the same
  path as `learn_input`, in iteration order, so later entries have fresher
  recency.
- `learn_word(word)` records a word without creating a line candidate. The app
  seeds slash-command names through this path; future callers can add
  MUD-specific vocabulary without pretending it is a submitted input line. V1
  keeps explicit vocabulary app-internal and non-persistent; script access and
  persistence are deferred to future Luau completion work. Explicit spelling is
  preserved verbatim; edge-punctuation trimming applies only to history-derived
  words.
- Empty/whitespace-only inputs are ignored. Duplicate lines/words collapse and
  refresh recency/order; candidate spelling is preserved.
- Only non-secret user submissions are learned. Secret input, script-generated
  `send`, and server output never enter the completer.
- History persistence remains owned by `halbarad-user-state`; completion has no
  new database. On startup, context switch, config delimiter change, history
  replacement, or script reload, the shell calls `reset()`, re-seeds app
  vocabulary through `learn_word`, then calls `learn_history` with the current
  entries. Seeding happens before `learn_history` so historical entries have
  fresher recency than freshly seeded built-ins.
- `reset()` clears explicit and input-derived vocabulary alike; no hidden
  split between surviving internal and history-derived entries.

`InputModel` remains the owner of composer, history, and completion session
state, and feeds submitted/loaded history into its `Completer`. History remains
authoritative for recall and reverse search; the completer only derives its
vocabulary from it.

## Matching semantics

Every completion is **prefix -> suffix**: the current input segment must be a
prefix of the candidate under the active case mode. The candidate edit may
replace the whole word or line range, but no fuzzy or mid-word matching is
offered.

### Word completion

- Operates on the token containing the cursor using
  `InputSyntax::token_range`; the cursor may be inside the token.
- Candidate words come from explicit learned words and words learned from
  inputs.
- The whole token range is replaced; candidates must be longer than the typed
  token and are limited by `limit_per_set`.
- Empty/whitespace-only tokens produce no word candidates.
- Learned words are normalized only during extraction from input lines; the
  query token is compared as typed. Typing terminal punctuation therefore ends
  word completion rather than matching the trimmed form.

### Line completion

- Operates on the full composer text when the cursor is at the end of the line;
  line morphologies in the middle of the composer are not completed in v1.
- Candidate lines come from learned inputs.
- A candidate must start with the full current line under the active case mode;
  exact matches are excluded.
- The replacement range is the full input text and the candidate text is the
  full line.

### Smart-case

`CaseMode` starts as `Smart` by default:

- if the query segment contains **no uppercase character**, matching is
  case-insensitive;
- if the query segment contains **one or more uppercase characters**, matching
  is case-sensitive.

The query segment is the word token for word completion and the full current
line for line completion. Casing detection is Unicode-aware, candidate spelling
is preserved, and common-prefix/case folding must not assume one character maps
to one lowercase byte or scalar. `CaseMode` stays internal to `CompletionConfig`
in v1; no shell config knob is exposed, though `Insensitive` and `Sensitive`
remain selectable in Rust without changing the matcher API.

When smart-case resolves to case-insensitive matching, common-prefix extension
uses the lowercase-folded common prefix so a lowercase query cannot gain
uppercase characters from extension (for example `lo` stays lowercase with
candidates `Look` and `look`). Accepting a single candidate still writes its
preserved spelling.

## Compound result behavior

- `CompletionSet` exposes two disjoint ranked sets: `words` and `lines`. Each
  is sorted by its own `score` descending; there is no combined ordering and
  scores are not comparable across sets.
- V1 provisional score for each set is recency within that set: most recently
  learned first. Ties use a deterministic text/order tie-break within the set.
  The ranking mechanism is ready to accept a future score without changing
  result semantics.
- Each set returns at most `limit_per_set` candidates; there is no cross-set cap
  or merge. The shell can ignore `lines` without affecting the word result.
- Deduplicate within each set, keeping the highest-ranked candidate; a string
  may independently appear in both `words` and `lines` because replacement
  ranges and semantics differ.
- Candidates carry their own replacement range. An active completion session
  picks one set and tracks its original replacement range and spelling; cycling
  stays within that set and replaces the tracked range.
- Common-prefix extension is computed within the selected set when candidates
  share one replacement range.

## Interaction and UI

Preserve the established composer interaction; this replaces the completion
model beneath it:

- In v1 the shell consumes only `CompletionSet.words`. `CompletionSet.lines` is
  still returned and ranked, but the shell ignores it before
  preview/Tab/common-prefix/cycling. Its initial request passes the existing
  8-candidate cap as `limit_per_set`.
- When a preview is active at the end of the composer (no selection, search, or
  sensitive mode), the selected word candidate renders inline as a dimmed ghost
  suffix after the typed token. Ghost text is derived at render time, wraps like
  composer text, never moves the cursor, and is never stored in composer state;
  the carousel remains responsible for showing alternatives and Tab/Escape
  semantics stay unchanged.
- Automatic ghost and carousel display use independent token-length thresholds
  (`completion_ghost_chars` and `completion_carousel_chars`; zero disables that
  automatic surface). Accepting the candidate already presented by automatic
  ghost preview does not reveal the carousel; explicit cycling or a fresh Tab
  with no active completion exposes it. The legacy `completion_preview_chars`
  sets both when the newer keys are absent.
- empty composer Tab recalls previous history;
- active completion Tab cycles candidates; preview-visible first Tab accepts the
  selected candidate without changing preview visibility;
- one candidate accepts directly; multiple same-range candidates extend to a
  longer common prefix when possible, otherwise open the carousel;
- Escape restores the original text and suppresses preview until the query
  changes;
- editing, cursor movement, paste, secret/character modes, and condition
  changes invalidate completion as before;
- the chrome renders candidate text in the existing right-aligned carousel,
  underlining the selected candidate.

Active-session tracking still records the original replacement range so
enabling line completion from `CompletionSet.lines` later does not require a
model redesign.

## Luau completers (future, not v1)

Do not put Lua types in `halbarad-input`. Keep the candidate/request model
language-neutral and keep a small internal source seam so a later app-level
adapter can add a script completion source without rewriting the facade.

A likely v2 shape, inspired by BlightMud:

- a Luau callback receives the full line, cursor, current token, and requested
  set or both sets;
- it returns structured candidates (replacement range or full line/word text),
  optionally a `lock`/priority flag to suppress lower-priority sources;
- callbacks are synchronous at completion time, bounded by the existing script
  time/memory limits, and errors fall back to built-in completions;
- script state is read through the existing script host/app boundary; no Lua
  handles or callbacks leak into `halbarad-input`.

This is deliberately excluded from v1 until the core learning, compound-result,
and smart-case behavior is proven.

### Future built-in command completer

Eventually, built-in command completion should be its own completer/source that
hooks on the beginning of the sentence (command position) rather than remaining
app vocabulary seeded through `learn_word`. It contributes word completions
only when the cursor is in a command position, and composes with the learned
word/line completers through the facade. V1 keeps the simple seeded-vocabulary
approach until that source seam exists.

## V1 settled defaults

- Smart-case is the default; `CaseMode` stays internal to `CompletionConfig`
  with no shell config knob in v1.
- Insensitive common-prefix extension adds lowercase folded characters; single
  candidate acceptance preserves candidate spelling.
- Minimum word length is 3 graphemes; ranking is per-set recency;
  `limit_per_set` is caller-owned and the shell passes 8.
- `learn_word` vocabulary is app-internal and non-persistent in v1; script
  access and persistence are deferred to Luau completion work.
- Reload/config/context changes clear active completion via `reset()`, reseed
  built-ins with `learn_word` before `learn_history`, and discard completion
  session state.

## Implementation slices

1. Add shared `InputSyntax`, route `split_compound_input`/submit and completion
   tokenization through it, and remove delimiter duplication.
2. Add `Completer`, request/candidate types, learned line/word stores, suffix
   matching, smart-case with folded common-prefix extension,
   `reset`/`learn_history`, request `limit_per_set`, independent per-set
   recency scoring, and unit tests in `halbarad-input`.
3. Replace the old `Completion::from_sources` scanner and active-session range
   tracking with the facade/snapshot model; wire history learning, reset/reload
   on delimiter changes, and command seeding.
4. Update shell chrome/state tests and PTY completion coverage for word
   completion, smart-case, learning, reset/reload, and verify line candidates
   are returned/ranked but ignored by the shell.
5. Document final defaults in help/backlog and keep scripted completion as a
   separate future backlog item.
