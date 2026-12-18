# Input Completion

**Status:** implemented (v1, preceding-word completion, and completion memory tracing)
**Last updated:** 2026-12-17
**Related:** `plan/backlog.md` B-036, B-097–B-099, `plan/architecture.md`,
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
- match case-insensitively while preserving candidate spelling;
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

`CompletionConfig` carries matching and sequence-index policy: minimum word
length and `max_sequence_words`. Defaults: candidate words at least 3 graphemes
for word-store fallback, and `max_sequence_words = 4`. Result count is
caller-owned through `CompletionRequest::limit_per_set`, not stored in config.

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

A closure over `split_compound_input` is not enough: fragment splitting only
separates compound fragments (for example `"say hi"` stays one fragment), while
word completion also needs word tokenization and the token range under the
cursor. Sharing one typed syntax object covers all three without drift. Future
script completers consume candidates/request data, not delimiter policy.

`split_commands` returns trimmed owned strings and drops empty segments, which
is sufficient for submission but not for completion: completion needs the byte
ranges of the current fragment and its words. `InputSyntax` will grow
span-aware fragment and word views using the same boundary rules; submitted
`InputLineFragment` entries remain trimmed and non-empty.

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
  new database. On startup, `UserContext` switch, config delimiter change,
  history replacement, or script reload, the shell calls `reset()`, re-seeds app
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

Every completion is **prefix -> suffix**: the current query text (word token or
full line) must be a prefix of the candidate under the active case mode. The
candidate edit may replace the whole word or line range, but no fuzzy or
mid-word matching is offered.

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

### Case matching

Completion matching is always case-insensitive for word, line, and sequence
lookup. V1 used smart-case detection; B-097 removed `CaseMode` and smart-case
auto-detection from the completion path so candidate matching and sequence keys
have one consistent policy.

Candidate spelling is preserved: accepting `Look` from `lo` writes `Look`, and a
single candidate accepts its stored spelling. Common-prefix extension uses the
lowercase-folded common prefix so a lowercase query cannot gain uppercase
characters from extension (for example `lo` stays lowercase with candidates
`Look` and `look`). Case folding is Unicode-aware and does not assume one
character maps to one lowercase byte or scalar.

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
- Automatic ghost and carousel display are controlled independently. Ghost is
  enabled by `completion_ghost` (default `true`) and uses separate grapheme
  thresholds for the first word of the current compound fragment
  (`completion_ghost_first_word_chars`, default `2`) and subsequent words
  (`completion_ghost_nth_word_chars`, default `1`). A first-word threshold of
  `0` is observationally equivalent to `1` because there is no empty-word
  query to complete; an nth-word threshold of `0` also shows next-word ghost
  immediately after trailing whitespace. Carousel display is enabled by
  `completion_carousel` (default `true`) with threshold
  `completion_carousel_chars` (default `5`). Zero is a real grapheme threshold,
  not a disable value. Accepting the candidate already presented by automatic
  ghost preview does not reveal the carousel; explicit cycling or a fresh Tab
  with no active completion exposes it.
- empty composer Tab recalls previous history;
- active completion Tab cycles candidates; preview-visible first Tab accepts the
  selected candidate without changing preview visibility;
- Shift-Tab cycles candidates backward, wrapping from an unstarted preview or
  completion to the last candidate and revealing the carousel; it has no history
  fallback;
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

## Preceding-word completion

### Terminology

The repository already owns the terms this design must not overload:

- **fragment** — a trimmed, non-empty shell compound segment
  (`InputLineFragment`, `SubmittedLineFragment`); completion's **current
  fragment** is the fragment containing the cursor. Because composing input is
  not yet a submitted line, the current fragment can be empty or partially
  typed; completion and submission must still use the same compound-delimiter
  boundaries from `InputSyntax`.
- **command** — reserved for `halbarad-command` slash/local commands. Words
  such as `k`, `open`, and `tell` in a fragment are server-submitted words, not
  `Command` variants. Use **first word of a fragment** rather than "command
  position" unless the feature is specifically slash-command completion.
- **context** — reserved for `UserContext` (endpoint/character history scope)
  and keymap `KeyContext`. Do not introduce a completion context type or use
  "context" for the words before the cursor.
- **prefix** — reserved for the character prefix in prefix -> suffix matching.
  Do not call a sequence of preceding words a prefix.
- **candidate** — existing `CompletionCandidate`; candidates stored by the new
  index are candidate words, not "postings".
- **word store** — existing `Completer.words` store of words learned from input
  history plus `learn_word` seeds, independent of preceding words. Its matching
  candidates are **word-store candidates** (fallback). Avoid calling this
  "global": it is not global state, `UserContext`, or Lua globals.

New terms limited to this feature:

- **preceding words** — normalized words before the current word token within
  the current fragment. They stop at the fragment boundary.
- **word token** — the word containing the cursor, matching
  `InputSyntax::token_range`.
- **word-sequence index** — the internal learned index keyed by words in a
  fragment; trie/node details are implementation-local.

### Learned index and query

Keep the existing word store unchanged. Add an internal word-sequence index.

`learn_input` and `learn_history` already tokenize each line through
`InputSyntax`; extend that path to split the line into fragments and tokenize
each fragment into words. For a word at position `i` with preceding words
`w0 .. w(i-1)`, record it as a candidate on the sequence node for every leading
sequence `w0 .. w(j-1)` with `1 <= j <= min(i, max_sequence_words)`. A sequence
node therefore holds candidate words observed after that word sequence in any
later position of a fragment. Longer matched sequences are more specific.

`learn_word` continues to seed only the word store. `reset()` clears both the
word store and the word-sequence index. Reloading history, changing
`compound_delimiter`, or switching `UserContext` rebuilds both through the
existing reset/reseed/relearn path.

On `Completer::complete`, derive once from the current request and `InputSyntax`:

- the **current fragment** containing the cursor,
- the **current word token** range and query text,
- the **preceding words** before that word token within the current fragment.

Walk the word-sequence index from the start of the current fragment along the
preceding words, up to `max_sequence_words`, collecting candidate words from
every matched sequence node. If an unseen word breaks the path, shorter matched
sequences remain available. For example:

- `k s`: preceding words `[k]`; `smuggler` learned after `[k]` outranks
  fallback `south` from the word store.
- `open s`: preceding words `[open]`; `stonedoor` outranks word-store
  candidates.
- `tell samwise d`: preceding words `[tell, samwise]`; `do` learned after both
  words outranks candidates learned only after `[tell]`.
- `tell frodo d`: the walk stops after `[tell]`; candidates learned after
  `[tell]` remain available.
- `k s; o`: `o` is in a new fragment, so its preceding words are empty and `k`
  does not influence it.

Merge the sequence candidates with word-store candidates. Preceding-word
evidence is a primary ranking signal, not a hard filter: the existing word store
remains fallback when no sequence candidate matches. Initially, a matched
sequence always outranks word-store candidates; whether a stale sequence should
yield to vocabulary from the current session is a B-098 fast follow. Rank within
`CompletionSet.words` by:

1. longer matched sequence of preceding words,
2. recency within that matched sequence,
3. word-store recency,
4. deterministic tie-break.

Deduplicate by candidate spelling, keeping the strongest match. Candidates keep
the current word token as their replacement range, so the existing ghost,
carousel, common-prefix, and cycling behavior needs no redesign. Matching
remains strict prefix -> suffix and uses the case-insensitive policy above. The
`min_word_graphemes` filter applies to word-store candidates; candidates
supported by matched preceding words are exempt so sequence-specific short
completions such as `do` or `xp` can appear.

`max_sequence_words` and the word-sequence index are internal. The initial
default is 4, wired as a Rust-level `CompletionConfig` knob for tuning and
debugging; B-097 does not expose a shell config key. Completion after a trailing
space (an empty word token) is out of scope for this slice and is tracked as
B-099.

### Efficiency and invariants

- Learning is one pass over each fragment's words; each word adds at most
  `max_sequence_words` candidate entries.
- Token text is shared/referenced rather than cloned per sequence node.
- Completion walks at most `max_sequence_words` nodes and scans candidates on
  matched nodes; it never scans history or re-tokenizes per candidate.
- `InputSyntax` remains the single authority for fragment and word boundaries;
  span-aware fragment views plus the existing word tokenization replace the
  need for completion to reimplement splitting.
- The existing shell consumes only `CompletionSet.words`; no interaction changes
  are required.

### Memory tracing

Completion uses a deterministic footprint proxy to catch index growth and tune
`max_sequence_words`:

- Tracks approximate owned bytes for the word store, line store, shared word
  text, sequence nodes, and sequence candidate entries. Reports
  `estimated_bytes` with component counts (`word_entries`, `line_entries`,
  `sequence_nodes`, `sequence_candidates`, `max_sequence_words`). This is an
  accounted-size proxy, not allocator-exact RSS.
- Emits `tracing::debug!` after bulk rebuilds (`learn_history`, and reset with a
  non-zero previous footprint) and during incremental `learn_input` when
  estimated bytes grow by a threshold (64 KiB) or input count (every 256
  inputs), so the diagnostics log shows growth without per-keystroke noise.
- `halbarad-input` uses the existing workspace `tracing` dependency. The default
  diagnostics filter (`halbarad=debug`) captures `halbarad_input` events.
- Accounting is internal and testable; no secrets or full history text are
  logged. Tests assert stats grow on sequence learning and return to zero on
  reset.
- Whole-process RSS is out of scope for B-097; if needed later, add a separate
  process memory trace rather than coupling platform APIs into `halbarad-input`.

### Settled decisions

- Preceding-word candidates initially rank ahead of word-store candidates.
  Whether stale sequences should yield to current-session vocabulary is tracked
  as **B-098**.
- Completion matching is always case-insensitive; smart-case detection and
  `CaseMode` are removed, simplifying both candidate matching and sequence keys.
- `min_word_graphemes` is waived for candidates supported by matched preceding
  words, allowing sequence-specific short completions such as `do` or `xp`.
- Ranking within a matched sequence uses recency only; frequency/count is not
  part of the initial slice.
- Completion after a trailing space (empty word token) is out of scope for this
  slice. Whether it evolves from line completion is tracked as **B-099**.
- `max_sequence_words` is 4, exposed as a Rust-level `CompletionConfig` knob for
  tuning and debugging. It is not a shell config key; promote it to shell config
  only if evidence shows per-user tuning matters.

## Luau completers (future, not v1)

Do not put Lua types in `halbarad-input`. Keep the candidate/request model
language-neutral and keep a small internal source seam so a later app-level
adapter can add a script completion source without rewriting the facade.

A likely v2 shape, inspired by BlightMud:

- a Luau callback receives the full line, cursor, current fragment, preceding
  words before the current word token, current word token, and requested set or
  both sets;
- it returns structured candidates (replacement range or full line/word text),
  optionally a `lock`/priority flag to suppress lower-priority sources;
- callbacks are synchronous at completion time, bounded by the existing script
  time/memory limits, and errors fall back to built-in completions;
- script state is read through the existing script host/app boundary; no Lua
  handles or callbacks leak into `halbarad-input`.

This is deliberately excluded until the core learning, compound-result, and
case-insensitive matching behavior is proven.

### Future slash-command source

Eventually, built-in slash-command completion should be its own source that
runs when the current word token is the first word of a fragment, rather than
remaining app vocabulary seeded through `learn_word`. It contributes word
completions only in that position and composes with the learned word/line
sources through the facade. V1 keeps the simple seeded-vocabulary approach
until that source seam exists.

## Settled defaults

- Completion matching is case-insensitive; smart-case/`CaseMode` were removed
  in B-097. Common-prefix extension adds lowercase folded characters; single
  candidate acceptance preserves candidate spelling.
- Minimum word length is 3 graphemes for word-store candidates; sequence-matched
  candidates are exempt. `max_sequence_words` defaults to 4. Ranking is per-set;
  `limit_per_set` is caller-owned and the shell passes 8.
- `learn_word` vocabulary is app-internal and non-persistent; script access and
  persistence are deferred to Luau completion work.
- Reload, config, or `UserContext` changes clear active completion via
  `reset()`, reseed built-ins with `learn_word` before `learn_history`, and
  discard completion session state.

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

### Preceding-word completion implementation slices

1. Extended `InputSyntax` with span-aware fragment ranges sharing the existing
   boundary rules; covers cursor at delimiters/whitespace and empty fragments.
2. Made completion matching case-insensitive and removed smart-case/`CaseMode`.
   Added the internal word-sequence index, learning from submitted/loaded
   history, reset/rebuild semantics, and merge/rank sequence candidates with
   word-store candidates in `Completer::complete`. Added
   `CompletionConfig::max_sequence_words` with default 4. Kept `CompletionSet`
   and candidate ranges unchanged.
3. Added completion footprint accounting and throttled `tracing::debug!`
   logging; tests cover stats growth/reset and knob default/override.
4. Added unit tests for `k s`, `open s`, `tell samwise d`, unseen-word backoff
   (`tell frodo d`), compound fragment reset, short completions, case-insensitive
   matching, and score ordering.
5. Added shell/PTY coverage for preceding-word ranking and compound fragment
   reset; updated docs/backlog.
