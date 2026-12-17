---
name: Powwow
website: https://www.hoopajoo.net/projects/powwow.html
source: https://github.com/MUME/powwow
license: GPL-2.0
platforms: [Linux, macOS, FreeBSD, "Windows (WSL2/Cygwin)"]
implementation: C
scripting: "Powwow command language (# commands)"
interface: terminal
---

# Powwow

## Research log

### 2026-12-17 — Initial scaffold

- Terminal client primarily aimed at DikuMUDs; implements a subset of telnet
  and the MUME remote editing protocol (edit texts on the MUD with a local
  editor).
- Descended from `cancan`, itself inspired by TinTin; uses `#` commands,
  aliases, actions, highlights, substitutions, variables, and loadable modules.
- Original author: Massimiliano Ghilardi; hosted by Steve Slaven at
  hoopajoo.net since 2005. The hoopajoo page carries the 1.2.x releases through
  1.2.23 (2021); the `MUME/powwow` repository carries active 2.0.x development.
- Build uses GNU autoconf; dependencies include zlib (MCCP + Unicode names),
  GnuTLS (unless `--disable-tls`), ncurses (unless `--enable-vt100`), optional
  PCRE2 and libgrapheme. Modules are unavailable on Cygwin.
- Optional Qt 6.8+ desktop launcher (`powwow-launcher`) manages MUD definition
  files and opens powwow in a terminal (Windows Terminal, iTerm2, or a configured
  terminal emulator); the core client remains terminal-based.
- Original hoopajoo page also lists Perl and SpiderMonkey plugin variants.

**Source links:** [MUME/powwow](https://github.com/MUME/powwow),
[hoopajoo powwow page](https://www.hoopajoo.net/projects/powwow.html),
[original mirror](https://www.hoopajoo.net/static/powwow-mirror/powwow/index.html),
[MUME client help](https://mume.org/help/clients).

### 2026-12-17 — Completion

- **1. Word and line completion: both supported.**
  - Default bindings are `Tab` → `&complete-word` and `M-Tab` → `&complete-line`; both are editing functions in the built-in table and can be rebound ([doc key table](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L2814-L2815), [edit.c#L146-L149](https://github.com/MUME/powwow/blob/master/src/edit.c#L146-L149)).
  - `&complete-word` completes the delimiter-bounded word at the cursor from the word completion list/history words (and static words), cycling on repeated Tab; in a `#` command it instead completes command names, arguments, and file names ([edit.c#L1639-L1721](https://github.com/MUME/powwow/blob/master/src/edit.c#L1639-L1721), [edit.c#L1492-L1637](https://github.com/MUME/powwow/blob/master/src/edit.c#L1492-L1637), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L2734-L2753)).
  - `&complete-line` completes the whole input line from history (`MAX_HIST` = 2048 lines), cycling on repeated M-Tab; `#put` puts a line into history for it ([edit.c#L1723-L1754](https://github.com/MUME/powwow/blob/master/src/edit.c#L1723-L1754), [defines.h#L95](https://github.com/MUME/powwow/blob/master/src/defines.h#L95), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L2815)).
  - Separate specialized completers also exist: command arguments/files, and Unicode character/emoji names while reading them (`C-x 8 Ret`, `C-x 8 e e`) ([arg_completions](https://github.com/MUME/powwow/blob/master/src/edit.c#L1348-L1393), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L2797-L2798)).
  - Note: `src/completion.c` and `powwow --completion bash|zsh` generate completion for powwow's *command-line arguments* in bash/zsh; they are not the in-client completer ([completion.c#L1-L6](https://github.com/MUME/powwow/blob/master/src/completion.c#L1-L6), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L136-L152), [man page](https://github.com/MUME/powwow/blob/master/man/powwow.6.in#L332-L357)).

- **2. Matching: prefix → suffix replacement; no fuzzy word replacement.**
  - Word completion finds the root from the cursor back to the current `#delim` delimiter, then requires a candidate to start with the root case-insensitively **and be longer** (`strncasecmp(p, root, root_len) == 0` plus `p[root_len] != '\0'`). It inserts only the unmatched suffix after the root; cycling deletes the previous suffix and inserts the next ([edit.c#L1677-L1694](https://github.com/MUME/powwow/blob/master/src/edit.c#L1677-L1694), [edit.c#L1639-L1721](https://github.com/MUME/powwow/blob/master/src/edit.c#L1639-L1721)).
  - `#delim` controls delimiters: `normal` uses space and `;`, `program` uses ` <>!=(),;"'{}[]+-/*%`, `custom` uses given chars plus space ([cmd.c#L932-L962](https://github.com/MUME/powwow/blob/master/src/cmd.c#L932-L962), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L2753-L2760)).
  - Line completion uses a case-sensitive prefix of the whole line (`strncmp(edbuf, hist[i], root_len) == 0`) and replaces the whole line ([edit.c#L1723-L1754](https://github.com/MUME/powwow/blob/master/src/edit.c#L1723-L1754), [match line](https://github.com/MUME/powwow/blob/master/src/edit.c#L1739)).
  - Command/argument completion also matches prefixes (`word_matches`: `strncmp`, or `strncasecmp` for file names where the filesystem ignores case or under `--windows`); one match inserts the word/separator, multiple matches extend the common prefix and list on a second Tab ([edit.c#L868-L874](https://github.com/MUME/powwow/blob/master/src/edit.c#L868-L874), [edit.c#L1492-L1637](https://github.com/MUME/powwow/blob/master/src/edit.c#L1492-L1637), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L2814)).
  - Exception outside the normal completer: character/emoji name input matches the start of each typed word, in order, against the start of words in the name — e.g. `gr sm al` completes to `greek small letter alpha` ([charname.c#L87-L117](https://github.com/MUME/powwow/blob/master/src/charname.c#L87-L117), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L2797)). That is a dedicated name matcher, not general fuzzy/subsequence word replacement. No fuzzy, typo, or subsequence matching exists in ordinary word/line completion [from source].

- **3. Built-in add commands: words yes; lines via `#put`; no pattern command.**
  - `#add {<text>|(<expr>)}` adds text/expression result to the dynamic word completion ring. Source splits on spaces/`;`, evaluates `(<expr>)`, and drops words shorter than `MIN_WORDLEN` (3); `#add` does not add to history ([cmd.c#L4055-L4078](https://github.com/MUME/powwow/blob/master/src/cmd.c#L4055-L4078), [defines.h#L92-L93](https://github.com/MUME/powwow/blob/master/src/defines.h#L92-L93), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L748-L762)). The word ring holds at most 4096 words ([defines.h#L93](https://github.com/MUME/powwow/blob/master/src/defines.h#L93), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L2986)).
  - `#addstatic {<text>|(<expr>)}` adds to a separate static list; entries are never overwritten, and `#save` does not save this list. Intended use is from `#init`, often `#exe <static-completions` ([cmd.c#L4055-L4078](https://github.com/MUME/powwow/blob/master/src/cmd.c#L4055-L4078), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L764-L777)).
  - `#put {<text>|(<expr>)}` adds a line to history (usable by M-Tab line completion) and also splits it into words for completion via current `#delim`, skipping `<3` chars, `#`-prefixed words, and secret-matching words ([cmd.c#L4080-L4088](https://github.com/MUME/powwow/blob/master/src/cmd.c#L4080-L4088), [edit.c#L795-L812](https://github.com/MUME/powwow/blob/master/src/edit.c#L795-L812), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L779-L800), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L2721-L2733)). There is no distinct `#addline`.
  - `#delim` changes word delimiters, which affects both splitting history/words and the root boundary for completion ([cmd.c#L932-L962](https://github.com/MUME/powwow/blob/master/src/cmd.c#L932-L962)).
  - Persistence is opt-in: both `opt_words` and `opt_history` default false; `#option +words` makes `#save` emit dynamic words as `#add` lines, and `#option +history` emits history lines as `#put` lines; static words remain unsaved ([main.c#L136-L138](https://github.com/MUME/powwow/blob/master/src/main.c#L136-L138), [utils.c#L2559-L2597](https://github.com/MUME/powwow/blob/master/src/utils.c#L2559-L2597), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L1632-L1640)).

- **4. Runtime scripting: words/lines/keys yes; commands only via native modules; patterns no.**
  - The command language runs `#add`, `#addstatic`, `#put`, `#delim`, and `#bind` at runtime from actions, aliases, `#init`, `#exe`, or loaded scripts. Documented example: `#action >reply ^$1 tells you={#print;#add $1}`, and a static-completions file of `#addstatic` commands loaded by `#init` ([manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L756-L777)). `#bind` can remap keys to `&complete-word` / `&complete-line`; `#keyedit <function>` invokes an editing function directly ([manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L2814-L2815), [cmd.c#L1499-L1514](https://github.com/MUME/powwow/blob/master/src/cmd.c#L1499-L1514), [manual](https://github.com/MUME/powwow/blob/master/doc/powwow.md.in#L988)).
  - Command names are completed from the live `commands` list, so commands added at runtime by a native module via `#module` (module's `powwow_init` calls `cmd_add_command`) become Tab-completable as `#name` commands ([edit.c#L1492-L1508](https://github.com/MUME/powwow/blob/master/src/edit.c#L1492-L1508), [cmd.c#L276-L386](https://github.com/MUME/powwow/blob/master/src/cmd.c#L276-L386), [module docs](https://github.com/MUME/powwow/blob/master/doc/README.modules), [sample plugtest.c](https://github.com/MUME/powwow/blob/master/src/plugtest.c)). Pure command-language scripts cannot define new commands.
  - There is no command/API to add completion matching rules or patterns; `#delim` only changes token boundaries and the matching algorithm is fixed in `edit.c` [from source]. `default_completions()` populates the initial static list at startup and carries a TODO about newly added commands ([edit.c#L1756-L1774](https://github.com/MUME/powwow/blob/master/src/edit.c#L1756-L1774)).
  - Native modules can call exported list helpers `put_word`, `put_static_word`, and `put_history` (declared in `edit.h`) from C command handlers ([edit.h](https://github.com/MUME/powwow/blob/master/src/edit.h#L73-L79), [edit.c#L1776-L1812](https://github.com/MUME/powwow/blob/master/src/edit.c#L1776-L1812)), but that still only appends to the same global lists.

- **5. Custom sub-completer/provider: unsupported.**
  - Command-argument completion is a compile-time fixed table `arg_completions[]` of command name → C function; there is no registration call. A module-added command has no entry, so `complete_command()` returns false and ordinary word completion handles its arguments ([edit.c#L1348-L1393](https://github.com/MUME/powwow/blob/master/src/edit.c#L1348-L1393), [edit.c#L1540-L1545](https://github.com/MUME/powwow/blob/master/src/edit.c#L1540-L1545)).
  - The module API exposes `cmdstruct` + `cmd_add_command`, while the editing-function table `internal_functions[]` is `const` and fixed; there is no callback type, per-command completer hook, or completion-provider registration in the public headers ([cmd.h](https://github.com/MUME/powwow/blob/master/src/cmd.h#L1-L28), [edit.h](https://github.com/MUME/powwow/blob/master/src/edit.h#L1-L86), [edit.c#L146-L149](https://github.com/MUME/powwow/blob/master/src/edit.c#L146-L149)). A C module could [inference] reach exported `words[]`/`wordindex` globals directly, but that mutates the shared global list, not a scoped provider.
  - Legacy scripting plugins add only `#perl` / `#javascript` commands: powwow-perl exposes `powwow::execute`/`powwow::get` (and can run `#add` indirectly through `execute`), and powwow-spidermonkey exposes `powwow.execute` / `powwow.get`; neither exposes completion registration ([powwow-perl page](https://www.hoopajoo.net/projects/powwow-perl.html), [powwow-perl-1.4 source tarball](https://www.hoopajoo.net/static/projects/powwow-perl-1.4.tar.gz), [powwow-spidermonkey page](https://www.hoopajoo.net/projects/powwow-spidermonkey.html), [powwow-spidermonkey-1.0 source tarball](https://www.hoopajoo.net/static/projects/powwow-spidermonkey-1.0.tar.gz)).
  - Conclusion: Powwow offers static/dynamic word lists, compiled-in per-command and file-name completers, and native C module hooks; it does not offer a user-script sub-completer.

- **6. User feedback around completion: no strong completion-specific feedback found.**
  - As of this check, the official [MUME/powwow tracker](https://github.com/MUME/powwow/issues?q=is%3Aissue) has four non-PR issues: #1 UTF-8 support (closed), #3 md5 hash operator, #4 `#rawprint`/latin-1 symbols, and #7 grapheme clusters; none concerns completion. Three PRs (#2 UTF-8 CPU bugfix, #5 miscellaneous changes, #6 `#substitute`) also do not concern completion ([issue list](https://api.github.com/repos/MUME/powwow/issues?state=all&per_page=100), [PR list](https://github.com/MUME/powwow/pulls?q=is%3Apr)). The repository has no GitHub Discussions enabled (`has_discussions: false`), and GitHub issue searches for `powwow completion` / MUME-org `powwow` found no completion reports ([GitHub issue search](https://github.com/search?q=powwow+completion&type=issues)).
  - Public web searches found no forum/Reddit completion complaint or praise thread; the [MUME wiki Powwow page](https://docs.mume.org/wiki/pages/Powwow) describes Powwow only as lightweight/basic scripting and largely superseded, with no completion discussion. A community client comparison on [ElvenRunes](https://elvenrunes.com/mume/clients.html) lists tab completion among Powwow's strengths (and says PowTTY lacked it), but gives no completion-specific pain points.
  - Historical changelog entries show fixes/features rather than user reports: cycling through completions (0.9.3), fixed screen corruption in `&complete-word`/`&complete-line` while MUD output arrived (1.2.2), built-in commands completed with Tab (older cancan/powwow), and Tab completing file names with spaces in 2.0.0 ([ChangeLog.old](https://github.com/MUME/powwow/blob/master/ChangeLog.old#L453), [ChangeLog.old#L774](https://github.com/MUME/powwow/blob/master/ChangeLog.old#L774), [ChangeLog.old#L1071](https://github.com/MUME/powwow/blob/master/ChangeLog.old#L1071), [ChangeLog.md#L50](https://github.com/MUME/powwow/blob/master/ChangeLog.md#L50), [hoopajoo 1.2.9 note](https://www.hoopajoo.net/projects/powwow.html)).
  - Limitations visible in docs/source — 4096-word cap, minimum 3-char words, prefix-only matching, unsaved `#addstatic`, no fuzzy matching, no completion-provider API — are [inference] likely pain points, but no direct user complaints about them were found in the searched trackers/forums.
