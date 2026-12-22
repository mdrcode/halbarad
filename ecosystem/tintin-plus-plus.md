---
name: TinTin++
website: https://tintin.mudhalla.net/
source: https://github.com/scandum/tintin
license: LGPL-2.1
platforms: [Linux, macOS, Windows, Android, iOS]
implementation: C
scripting: TINTIN command language
interface: terminal
---

# TinTin++

## Research log

### 2026-12-17 — Initial scaffold

Seeded from the archived ecosystem survey in
[scripting-semantics-research.md](../plan/archive/scripting-semantics-research.md)
and
[scripting-ecosystem-compat.md](../plan/archive/scripting-ecosystem-compat.md).

- Console MUD client (aka `tt++`) built around its own `#` command language,
  not Lua. Definitions live in command files loaded with `#read`/`#write`.
- Actions/triggers use priorities 0–9 and PCRE2; equal priorities sort
  alphabetically. The manual documents a limitation of only one action firing
  per line. Substitutions run between low- and high-priority stages.
- Aliases expand command text; recursion is explicitly not checked.
- Output mutation is split across separate action, gag, highlight, and
  substitution stages.
- GMCP arrives as raw telnet subnegotiation events; scripts can access raw
  values/JSON rather than a pre-parsed client object.
- Archived performance finding: PCRE2 dominated a 200k-line trigger workload;
  enabling PCRE2 JIT for cached patterns improved trigger-heavy runtime by ~31%,
  while enabling it for one-shot `#regexp`/`#replace` made those ~34% slower.
- Official page lists Android/iOS support via Termux/iSH; Windows port is
  WinTin++.

**Source links:** [Manual](https://tintin.mudhalla.net/manual),
[PCRE manual](https://tintin.mudhalla.net/manual/pcre.php),
[Action](https://tintin.mudhalla.net/manual/action.php),
[Substitute](https://tintin.mudhalla.net/manual/substitute.php),
[GMCP notes](https://dunemud.net/tintin/gmcp_setup).

### 2026-12-17 — Completion

Checked the manual pages (`#tab`, `#cursor`, editing, history, macro), source at
[`f640973`](https://github.com/scandum/tintin/tree/f640973a11e6012dfcb5d27d25cc876618ea7c00)
(2.02.62), the `mods/igr.mods` changelog, release news, all 106 issues + 63 PRs
and 120 GitHub discussions, plus a community wiki.

1. **Word completion, not line completion.**
   - Tab/shift-Tab are documented as "complete word forward/backward"
     ([editing manual](https://tintin.mudhalla.net/manual/editing.php),
     [help.c L1526-L1528](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L1526-L1528)).
   - `cursor_tab_forward` backs up to the current word start
     (`cursor_move_left_word`), caps input there (`inputline_cap`), inserts a
     candidate, and moves to end
     ([cursor.c L2816-L2868](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/cursor.c#L2816-L2868)).
     It returns early on empty input or a trailing space
     ([inputline_tab_valid](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/cursor.c#L220-L232)).
   - All four sources are word based: `LIST` matches stored entries, `SCROLLBACK`
     and `INPUT` tokenize lines on whitespace and `; . , ! ? : " [ ]`
     ([scrollback](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/cursor.c#L2567-L2693),
     [input](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/cursor.c#L2695-L2814)),
     and `DICTIONARY` walks the compiled-in `a`–`z` wordlist
     ([dict.c](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/dict.c#L168-L241)).
     Whole-line recall is separate (`#cursor history next/prev/search`,
     Ctrl-R/arrows; [history manual](https://tintin.mudhalla.net/manual/history.php)).
   - Multi-word tab entries exist (changelog: "Fixed tab bug with multi-word
     tabs", 2.01.1,
     [igr.mods L2123](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/mods/igr.mods#L2123)),
     so a word prefix can expand to a phrase, but matching/replacement still
     anchors at the current word, not line start.

2. **Strict prefix → suffix word replacement; no fuzzy matching.**
   - Matching is only prefix comparison (`strncmp`/`strncasecmp`) at word start
     ([cursor.c L2515-L2565](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/cursor.c#L2515-L2565));
     `CASELESS` is the only matching toggle
     ([cursor manual](https://tintin.mudhalla.net/manual/cursor.php)). No
     substring, regex, or fuzzy/edit-distance matching.
   - The candidate replaces the typed word prefix; repeated Tab/shift-Tab cycles a
     candidate stack in `LIST_COMMAND`, trying sources in fixed order
     LIST → SCROLLBACK → INPUT → DICTIONARY
     ([cursor.c L2837-L2866](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/cursor.c#L2837-L2866)).
   - `#tab` entries are literal strings (variables/functions are substituted when
     `#tab` runs, [trigger.c L1167-L1181](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L1167-L1181));
     completion never applies a script pattern.

3. **Built-in add/remove commands.**
   - `#tab {word}` adds/updates an entry in the alphabetically sorted `TAB` list
     (`SORT_ALPHA`, [tables.c L39](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L39));
     bare `#tab` lists it. `#untab {pattern}` removes entries (exact lookup, then
     anchored `match()`; [trigger.c L1185-L1190](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L1185-L1190));
     it has no dedicated manual page (mentioned under `#tab`,
     [tab manual](https://tintin.mudhalla.net/manual/tab.php)).
   - `#cursor tab ...` configures completion, not data: `LIST`, `SCROLLBACK`,
     `INPUT`, `DICTIONARY`; `FORWARD`/`BACKWARD`; `CASELESS`; `COMPLETE` (makes
     completion work while editing; otherwise Tab inserts spaces in edit mode;
     [cursor manual](https://tintin.mudhalla.net/manual/cursor.php),
     [cursor.c L2982-L3024](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/cursor.c#L2982-L3024)).
     Default key rows: Tab (`\t`) → `L I S F`
     (list+input+scrollback+forward), shift-Tab (`\e[Z`) → `L I S B`
     ([tables.c L829-L830](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L829-L830)).
   - No `#complete` command; command table has only `tab` and `untab`
     ([command.c L323](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/command.c#L323),
     [L342](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/command.c#L342)).
     No command adds a whole line to a line completer; additions are words/phrases.
     `#history insert {command}` adds to input history
     ([history manual](https://tintin.mudhalla.net/manual/history.php)), whose
     words `INPUT` later completes. The dictionary is compiled-in
     ([dict.h](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/dict.h#L17))
     and has no add/remove command. No automatic command introspection: `TAB`
     starts empty and must be populated by scripts (or words come incidentally from
     input/scrollback).
   - Quirk (source observation, f640973): `#config {AUTO TAB}` is documented as
     "Buffer lines used for tab completion"
     ([help.c L1042](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L1042),
     [config.c L66-L69](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/config.c#L66-L69)),
     but `scrollback_tab` is only written/initialized
     ([config.c L379-L395](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/config.c#L379-L395),
     [main.c L626](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/main.c#L626),
     [session.c L406](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/session.c#L406));
     no completion code reads it, so it appears ineffective in 2.02.62.

4. **Runtime script additions.**
   - Yes for words/commands as literal strings: `#tab`/`#untab` are ordinary
     commands callable from aliases, triggers, events, etc. `#tab` substitutes
     `$var`/functions at call time
     ([trigger.c L1169](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L1169));
     `TAB` is a per-session, inheritable list
     ([tables.c L39](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L39)).
     [Inference] scripts can refresh candidates on GMCP/events by adding/removing
     `#tab` entries; no official recipe found.
   - Lines only indirectly via `#history insert` (then tokenized by `INPUT`).
     Patterns: unsupported as completion matchers; only `#untab` removal applies a
     pattern.

5. **Custom sub-completer/callback: unsupported.**
   - No extension point or script callback: `cursor_tab_forward` hardcodes the
     four C sources and `#cursor tab` only toggles them
     ([cursor.c L2837-L2860](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/cursor.c#L2837-L2860)).
     A community wiki likewise notes no equivalent of Mudlet's
     `addCmdLineSuggestion` and no clean way to feed live GMCP item keywords
     ([TelosMUD wiki](https://double-nibble.com/TinTin-Samples.html#tab-completion)).
   - Workarounds: (a) maintain `TAB` via `#tab`/`#untab` from script events;
     (b) rebind Tab with `#macro \t {...}`—the manual's own example is
     `#macro \t #cursor tab list scrollback caseless forward`
     ([tab manual](https://tintin.mudhalla.net/manual/tab.php)); macros are checked
     before built-in cursor keys
     ([input.c L429-L512](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/input.c#L429-L512)).
     [Inference] a macro could call an alias using `#cursor get` / `#cursor delete
     word left` / `#cursor set` to approximate a provider, but `#cursor set` only
     inserts at cursor
     ([cursor.c L2446-L2462](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/cursor.c#L2446-L2462))
     and no example or guarantee was found.

6. **User feedback.**
   - No dedicated completion issue/PR/discussion found: all 106 issues + 63 PRs
     and 120 discussions (titles/bodies) were checked 2026-12-17. Nearest hits are
     unrelated: #171 quotes `AUTO TAB` in an `#info config` request, #315 is a
     Ctrl-R history-search regression. No substantive Reddit/MudBytes/forum thread
     found; the site's "Forum" link now points to GitHub Discussions
     ([news page](https://tintin.mudhalla.net/news.php)).
   - Official backlog lists gaps: TODO `tab completion on directory structure.`
     ([TODO L240](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/TODO#L240))
     and ROADMAP `dictionary +tabbing`
     ([TODO L315](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/TODO#L315)).
   - Changelog shows incremental fixes/features and community patches:
     forward/backward completion patch by Ben Love (1.99.6,
     [igr.mods L2799](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/mods/igr.mods#L2799);
     credited in [cursor.c L2511-L2513](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/cursor.c#L2511-L2513)),
     multi-word tab fix (2.01.1, L2123), input-history tab (2.02.51,
     [L88](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/mods/igr.mods#L88)),
     caseless+dictionary (2.02.12,
     [L421-L424](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/mods/igr.mods#L421-L424)),
     list/scrollback forward/backward before changing custom tab settings
     (2.02.00,
     [L1021-L1026](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/mods/igr.mods#L1021-L1026)),
     scrollback auto-tab (1.99.0,
     [L2922-L2924](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/mods/igr.mods#L2922-L2924)).
   - Strongest concrete pain point found is the community wiki's missing
     programmatic suggestion API for unseen words ([TelosMUD
     wiki](https://double-nibble.com/TinTin-Samples.html#tab-completion)).
     GitHub feedback volume on completion is effectively zero.

### 2026-12-21 — Scripting lifecycle

Re-checked the [read](https://tintin.mudhalla.net/manual/read.php),
[class](https://tintin.mudhalla.net/manual/class.php),
[config](https://tintin.mudhalla.net/manual/config.php),
[script](https://tintin.mudhalla.net/manual/script.php),
[session](https://tintin.mudhalla.net/manual/session.php) and
[local](https://tintin.mudhalla.net/manual/local.php) manuals plus source at
[`f640973`](https://github.com/scandum/tintin/tree/f640973a11e6012dfcb5d27d25cc876618ea7c00)
(2.02.62). Headline: TinTin++ has no script/plugin/package object and no
file-level reload or unload. `#read` immediately interprets and merges a command
stream into a session's definition lists; `#script` is an unrelated shell
subprocess command.

1. **Startup and loading are explicit; there is no rc file.**
   - `init_tintin` creates `~/.tintin`, sets defaults in C, and auto-reads only
     `history.txt`; on exit it writes `history.txt` if history changed
     ([main.c L533-L540](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/main.c#L533-L540),
     [L626-L651](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/main.c#L626-L651),
     [L664-L669](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/main.c#L664-L669),
     [L755-L760](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/main.c#L755-L760)).
     The changelog states "Defaults are no longer in a default .rc file"
     ([NEWS L355](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/NEWS#L355)).
   - Scripts load only via explicit CLI input: `-e {commands}`, `-r {file}`, a
     positional command file, or `telnet://` as a session
     ([main.c L351-L397](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/main.c#L351-L397),
     [L471-L487](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/main.c#L471-L487)).
     The positional file is read before `PROGRAM START` fires. A file passed as
     the fourth argument to `#session {name} {host} {port} {file}` is read only
     after a successful connect, immediately before `SESSION CREATED`
     ([session.c L530-L535](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/session.c#L530-L535);
     [session manual](https://tintin.mudhalla.net/manual/session.php)).
   - `#config` is runtime configuration, not file loading. It mutates the
     current session's live fields and records an entry in `LIST_CONFIG`
     ([config.c L305-L376](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/config.c#L305-L376));
     persistence is only via explicit `#write`
     ([config manual](https://tintin.mudhalla.net/manual/config.php),
     [NEWS L324-L325](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/NEWS#L324-L325)).
   - `#script` is not a script loader. It runs `popen`: with one argument, each
     stdout line is executed as a TinTin command; with two arguments, stdout
     lines are stored in the named list variable
     ([system.c L84-L156](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/system.c#L84-L156);
     [script manual](https://tintin.mudhalla.net/manual/script.php)).
   - `#read {file}` reads and preprocesses the entire file before executing any
     line, then feeds each line to `script_driver` in the current session
     ([files.c L43-L58](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L43-L58),
     [L288-L304](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L288-L304),
     [L336-L357](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L336-L357)).
     Definitions merge into the current session; duplicates overwrite (manual
     wording: "merged with the currently loaded commands. Duplicate commands are
     overwritten", [read manual](https://tintin.mudhalla.net/manual/read.php)).
     There is no registry mapping files to definitions.
   - Read quirks (source): the very first raw byte must satisfy `ispunct`, so a
     leading blank line or space fails with `INVALID START OF FILE`
     ([files.c L49-L58](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L49-L58));
     if the first surviving character differs from `TINTIN CHAR`, `#read`
     globally changes `gtd->tintin_char` with a warning
     ([files.c L306-L323](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L306-L323),
     [config.c L1230-L1246](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/config.c#L1230-L1246));
     unbalanced braces or `/* */` comments abort the whole read before
     execution ([files.c L288-L304](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L288-L304)),
     and `/*` is only recognized at brace depth 0 during preprocessing
     ([files.c L138-L143](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L138-L143)).

2. **Isolation and shared state: per-session lists, no module boundary.**
   - Definitions (actions, aliases, macros, events, variables, tickers, etc.)
     are rows in a session's lists. `gts` (the startup session) is a template:
     creating a session deep-copies `gts` lists whose table flag has
     `LIST_FLAG_INHERIT` (recompiling regexes, copying nested variables, and
     resetting ticker timers), and copies session/config fields
     ([session.c L399-L437](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/session.c#L399-L437),
     [data.c L59-L137](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L59-L137)).
     This is a snapshot: later changes to `gts` do not propagate to existing
     sessions. `#config inheritance off` skips non-config script lists but still
     copies config/session fields
     ([session.c L420-L437](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/session.c#L420-L437);
     [igr.mods L1971-L1973](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/mods/igr.mods#L1971-L1973)).
     `#all` and `#session {name} {cmd}` explicitly run commands in other
     sessions ([session.c L20-L40](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/session.c#L20-L40),
     [parse.c L462-L474](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/parse.c#L462-L474)).
   - Regular variables are session-global; new sessions inherit copies. `#local`
     allocates on the current `script_driver` stack frame's local list, searches
     locals before session variables, and is freed when the frame pops
     ([tokenize.c L479-L518](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tokenize.c#L479-L518),
     [nest.c L24-L56](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/nest.c#L24-L56),
     [variable.c L108-L218](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/variable.c#L108-L218);
     [local manual](https://tintin.mudhalla.net/manual/local.php)).
   - Classes are tags, not namespaces: new class-capable nodes copy
     `ses->group` into `node->group`
     ([data.c L201-L208](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L201-L208)).
     All class-eligible lists are in
     [tables.c L21-L42](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L21-L42):
     action, alias, button, config, event, function, gag, highlight, macro,
     pathdir, prompt, substitute, tab, ticker, variable. `LIST_DELAY`, paths,
     commands, history and terrain are not class-scoped. Proper class nesting
     re-activates the previous open class on `close`; NEWS warns old scripts
     that fail to close classes can misbehave
     ([NEWS L156-L158](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/NEWS#L156-L158),
     [class.c L234-L279](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L234-L279)).
   - There is no script/plugin registration API; built-in commands live in a
     static table
     ([command.c L255-L350](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/command.c#L255-L350)).
     User commands are aliases/macros in session lists, resolved before
     raw MUD input ([parse.c L219-L245](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/parse.c#L219-L245)).

3. **Deletion/unload APIs (exact command names).**
   - Per-list removers: `#unaction`, `#unalias`, `#unbutton`, `#undelay`,
     `#unevent`, `#unfunction`, `#ungag`, `#unhighlight`, `#unlocal`,
     `#unmacro`, `#unpathdir`, `#unprompt`, `#unsubstitute`, `#untab`,
     `#unticker`, `#unvariable`
     ([command.c L328-L344](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/command.c#L328-L344)).
     Canonical ticker removal is `#unticker`; `#untick` is accepted as an
     abbreviation because `find_command` uses `is_abbrev`
     ([tokenize.c L442-L462](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tokenize.c#L442-L462)).
     `#undelay` dispatches to ticker removal if the first arg starts with a
     letter, otherwise delay removal
     ([trigger.c L538-L552](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L538-L552)).
   - Removal takes an exact key fast path, otherwise matches all entries with
     TinTin wildcard `match()` and deletes every match; no match prints
     `#<COMMAND>: NO MATCHES FOUND`
     ([data.c L1021-L1082](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L1021-L1082)).
     `#unvariable` also handles nested variables
     ([variable.c L86-L109](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/variable.c#L86-L109)).
     `#kill {list} [pattern]` / `#kill all` clears whole lists (skipping hidden
     lists and `PATHDIR` for `all`)
     ([data.c L1088-L1139](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L1088-L1139)).
   - `#class {name} clear` deletes all class-tagged nodes but keeps the class and
     any saved snapshot; if active it closes the class
     ([class.c L155-L177](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L155-L177),
     [L213-L232](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L213-L232)).
     `#class {name} kill` clears, closes, removes the class, and frees its saved
     data ([class.c L385-L410](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L385-L410),
     [data.c L401-L417](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L401-L417)).
     `#class {name} read {file}` opens the class, calls `#read`, closes
     ([class.c L480-L489](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L480-L489)).
   - `#zap [session]` destroys a session (`#zap` on `gts` calls `#end`);
     `#end` terminates the client
     ([session.c L236-L286](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/session.c#L236-L286),
     [misc.c L105-L119](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/misc.c#L105-L119)).
   - **No file-level unload or reload command exists.** `#read` records no
     source provenance; re-reading a file overwrites same-key definitions but
     never deletes keys that disappeared from the file. There is no `#unread`,
     `#unload` or plugin API; suggestions map a typo `#load` to `#read`
     ([tables.c L61-L75](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L61-L75)).

4. **Automatic vs manual cleanup.**
   - Automatic: local variables die when their script frame ends; one-shot
     `#delay` nodes are removed before their command runs
     ([update.c L960-L1000](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/update.c#L960-L1000));
     one-shot named delays (stored as tickers with `shots = 1`) decrement and
     disappear on fire ([trigger.c L502-L534](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L502-L534),
     [update.c L927-L948](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/update.c#L927-L948));
     session destruction frees all session lists; node and session memory is
     freed later in `memory_update`
     ([data.c L437-L456](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L437-L456),
     [update.c L1094-L1105](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/update.c#L1094-L1105),
     [session.c L743-L803](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/session.c#L743-L803)).
   - Manual: all long-lived handlers (actions, aliases, macros, events, tickers,
     functions, etc.) persist until explicit `un*`/`#kill`, class clear/kill,
     session teardown, or client exit. There is no automatic "unload when a
     file/session ends" for inherited copies in other sessions.
   - Lifecycle hooks exist as events, not callbacks registered per script:
     `READ ERROR`, `READ FILE`, `CLASS CLEAR` (before deletion),
     `CLASS DESTROYED`, `CLASS ACTIVATED`/`DEACTIVATED`, `CLASS LOAD`,
     `CONFIG`, `SESSION DESTROYED`, and `PROGRAM TERMINATION`
     ([tables.c L909-L913](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L909-L913),
     [L972-L976](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L972-L976),
     [L1014-L1017](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L1014-L1017)).
     `#class kill` fires `CLASS CLEAR` before deleting members and
     `CLASS DESTROYED` after ([class.c L155-L192](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L155-L192)).
   - Client exit fires `PROGRAM TERMINATION` and writes history, but does not
     auto-save scripts or configuration; only explicit `#write`/`#class write`
     persists definitions.

5. **Dangling state and persistence after deletion.**
   - Stored definitions are not rewritten when targets are deleted; names are
     resolved when executed. Deleting an alias that an action or ticker still
     invokes causes the line to fall through to ordinary MUD input
     (`write_mud`) rather than raising an unknown-alias error
     ([parse.c L225-L244](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/parse.c#L225-L244)).
     Unknown `#` commands print an error, fire `UNKNOWN COMMAND`, and do not
     send to the MUD ([parse.c L489-L543](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/parse.c#L489-L543)).
   - Deleting a class does not remove what class scope never tagged: unnamed
     `#delay` timers live in `LIST_DELAY` (not class-capable) and survive
     `#class clear`/`kill`, so a pending delay can still fire after its script's
     aliases/variables are gone
     ([tables.c L27](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L27),
     [trigger.c L502-L533](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L502-L533)).
   - Deleting/redefining entries does not update `node->group` on overwrite:
     `update_node_list` updates arg2/arg3/arg4 in place but leaves the original
     class tag. Re-defining a class-A handler inside class B keeps it owned by A
     ([data.c L264-L345](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L264-L345)).
     [Inference] this makes "reload under a new class" silently retain old
     ownership and cleanup behavior. Redefining a ticker also resets its timer
     timestamp ([data.c L285-L295](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L285-L295)).
   - `#class clear`/`kill` deleting a `CONFIG` node does not revert the live
     setting: `clear_class` only deletes list nodes, while `#config` has already
     mutated session/config fields
     ([class.c L155-L177](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L155-L177),
     [config.c L345-L363](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/config.c#L345-L363)).
     The setting only changes again if `#config` is re-run.
   - `#class save` snapshots class entries into memory (`write_node` format);
     `#class load` re-reads that snapshot with `read_file` but does not clear the
     class first, so entries added/modified after save remain unless cleared
     ([class.c L412-L442](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L412-L442),
     [L491-L533](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L491-L533);
     [class manual](https://tintin.mudhalla.net/manual/class.php)).
     `#class kill` frees the saved snapshot.
   - `#write` writes only `LIST_FLAG_WRITE` lists, only nodes with
     `node->group == ""` and `shots == 0`; class-tagged definitions are omitted
     and must use `#class write` or `#class save`
     ([files.c L436-L469](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L436-L469),
     [tables.c L21-L42](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L21-L42);
     [igr.mods L2555](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/mods/igr.mods#L2555)).
     Deleting a definition removes it from future writes, but existing files on
     disk stay stale until rewritten. `#write` does not include commands,
     delays, paths, terrain or class nodes.

6. **Error behavior.**
   - Missing `#read` file prints `#READ {file}: FILE NOT FOUND.`, fires
     `READ ERROR`, returns, and the calling script continues
     ([files.c L20-L41](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L20-L41)).
     First-byte, brace or comment validation failures likewise fire `READ ERROR`
     and abort the read before executing commands; successful completion fires
     `READ FILE` ([files.c L363-L392](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L363-L392)).
   - Runtime errors inside a loaded file are not transactional: commands before
     a failing line already took effect, and the remaining lines continue. Bad
     regex patterns compile to `NULL` with no error print, and matching silently
     returns false ([regex.c L255-L281](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L255-L281),
     [L113-L116](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L113-L116),
     [L1312-L1320](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L1312-L1320)).
   - Alias recursion is explicitly unchecked ("doesn't baby sit",
     [alias help](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L2295-L2297));
     there is no cycle detector in alias dispatch. [Inference] self-recursive
     aliases can exhaust the stack; source has a 1000-entry script stack and a
     300-deep command debug guard but no user-facing recursion error
     ([tintin.h L199](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tintin.h#L199),
     [debug.c L18-L66](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/debug.c#L18-L66)).
   - `#script` ignores `pclose` exit status; only `popen` failure raises a system
     error. It blocks synchronously, and commands emitted on stdout persist
     exactly like manually typed commands
     ([system.c L84-L156](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/system.c#L84-L156)).

7. **Practical gotchas.**
   - To approximate file unload, wrap loads in `#class {plugin} read file.tin`
     and unload with `#class {plugin} kill`; audit for unnamed `#delay`,
     persisted configs, and cross-session references, which class cleanup does
     not cover
     ([class.c L480-L489](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L480-L489),
     [class manual](https://tintin.mudhalla.net/manual/class.php)).
     [Inference] This is the closest built-in equivalent to a file-level unload.
   - Start script files with a punctuation command char (`#`) on byte 1; leading
     whitespace or a wrong first char changes global command parsing or fails
     the read.
   - Re-reading a file does not remove obsolete definitions; stale aliases,
     actions, events and tickers keep running. Explicitly delete old keys or
     kill the class before reload.
   - Don't rely on `#write` for class-scoped scripts, and remember that
     `#config`/`#alias` runtime changes are in-memory only until explicitly
     written.
   - Deleting an alias does not delete actions/events that call it; leftover
     calls can turn into outbound MUD commands. Delete dependent handlers and
     pending delays/tickers together. No `.tintinrc` exists in 2.02.62; load a
     startup file via CLI or a `PROGRAM START` hook.

### 2026-12-21 — Deferred scripting follow-ups

Pinned source: [`f640973`](https://github.com/scandum/tintin/tree/f640973a11e6012dfcb5d27d25cc876618ea7c00)
(2.02.62, upstream HEAD checked 2026-12-21). Source inspection only; no build
or runtime tests were run for this entry. Existing completion and
scripting-lifecycle entries above cover `#read`/`#write`, `#script` blocking and
exit-status behavior, recursion warnings, and no-provenance loading; this entry
gap-fills B-058, B-059, B-060, B-062, B-064, B-096 from
[backlog.md](../plan/backlog.md) and
[scripting-design-v1.md](../plan/archive/scripting-design-v1.md). All links below are
at `f640973`.

1. **B-058 — package management, trust, permissions.**
   - **What exists:** none of a package object, manifest, dependency solver,
     install/update/remove command, repository policy, signature check, or
     capability/permission gate. The command table has no package-related
     entries ([command.c L255-L350](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/command.c#L255-L350)).
     A search across `src/` and `docs/` for `package`, `manifest`,
     `signature`, `sandbox`, `permission`, `trust`, `install`, `capability`,
     `update` finds only autotools boilerplate and three TODO items:
     `Add #config sandox` ([TODO L63](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/TODO#L63)),
     `Add file handler to deal with global file access and file restriction for sandbox`
     ([TODO L67](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/TODO#L67)),
     and `sandbox mode to disable shell integration.`
     ([TODO L167](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/TODO#L167)).
     TODO L74's "package repositories" note is about OS/distro packaging
     instructions, not an in-client repository mechanism.
   - **Shell escapes are first-class and ungated.** `#script` calls `popen`; with
     one argument it executes stdout lines as TinTin commands, with a named list
     it stores stdout lines ([system.c L84-L156](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/system.c#L84-L156);
     manual help recommends it for php/perl/ruby/python
     ([help.c L4586-L4604](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L4586-L4604))).
     `#system` calls libc `system()` on `/bin/sh` ([system.c L271-L306](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/system.c#L271-L306));
     `#run` uses `forkpty` + `execv("/bin/sh", ...)` to turn a shell command into
     a pty-backed session with full scripting
     ([system.c L31-L81](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/system.c#L31-L81),
     [help.c L4415-L4429](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L4415-L4429)).
     None of these paths checks a permission or prompts.
   - **Filesystem/network access is also ungated.** `#read`/`#write` open arbitrary
     paths with no root restriction ([files.c L20-L41](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L20-L41),
     [L418-L434](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L418-L434));
     `#log` exposes `make`, `move`, and `remove` directory/file operations
     ([log.c L37-L47](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/log.c#L37-L47));
     `#scan` reads files/directories (`csv`, `dir`, `file`, `forward`, `json`,
     `tsv`, `txt`) ([scan.c L49-L58](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/scan.c#L49-L58));
     `#edit read`/`#edit write` and `#textin` also read/write arbitrary paths
     ([edit.c L167-L239](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/edit.c#L167-L239),
     [system.c L309-L345](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/system.c#L309-L345)).
     Network sessions are ordinary commands (`#session`, `#ssl`, `#chat`) with
     no capability layer. [Inference] any loaded script runs with the full
     privileges of the TinTin++ process/user account.
   - **Gotchas:** the only install/unload vocabulary is convention: load a file
     under `#class {pkg} read file.tin`, unload with `#class {pkg} kill` (see
     lifecycle entry); no signature/version/dependency metadata, checksum, or
     provenance is recorded. `#system` gives no captured stdout/exit status, and
     `#script`'s command-execution mode lets a subprocess inject arbitrary
     TinTin commands (see lifecycle entry for blocking/pclose). `#write` only
     blocks `.map` unless `FORCE` ([files.c L418-L434](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L418-L434)).

2. **B-059 — portability tests and PUC Lua oracle.**
   - **No external scripting runtime.** TinTin's command language is implemented
     directly in C (tokenizer/parser/substitution/math:
     [tokenize.c](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tokenize.c),
     [parse.c](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/parse.c),
     [substitute.c](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/substitute.c),
     [math.c](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/math.c)).
     The TODO's "won't be implemented" section explicitly rejects Lua or any
     other embedded scripting language
     ([TODO L444-L446](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/TODO#L444-L446)).
     A PUC Lua oracle is therefore inapplicable; a future translation oracle
     would have to be the pinned `tt++` binary itself [inference].
   - **Testing is build-smoke only.** There is no `tests/` directory, fixture
     suite, or assertion framework in the repo. CI builds on
     `ubuntu-latest` and `macos-latest` and runs two smoke checks: Linux
     `./tt++ -V` greps `TinTin++`; macOS `./tt++ -H -l validate` greps
     `Invalid: zero`
     ([build.yml L5-L60](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/.github/workflows/build.yml#L5-L60)).
     `-l validate` invokes `#test validate`, which runs `validate()` (only checks
     that `command_table` is alphabetically sorted) and then packs/unpacks an
     embedded `validate.h` script through the language
     ([main.c L376-L382](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/main.c#L376-L382),
     [main.c L130-L141](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/main.c#L130-L141),
     [misc.c L338-L367](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/misc.c#L338-L367)).
     `#test` is an undocumented developer switch (`bla`/`bli` timers, `gui`,
     `gmcp`, `pack`/`unpack`, `rain`, `regex`, `validate`) with no help entry
     ([command.c L324](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/command.c#L324),
     [misc.c L164-L370](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/misc.c#L164-L370)).
   - **Portability surface.** Autotools configure requires PCRE2 and zlib,
     optionally detects GnuTLS/zstd and checks POSIX `popen`, `forkpty`, pty
     headers, sockets
     ([configure.ac L64-L114](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/configure.ac#L64-L114)),
     with a `forkpty` fallback
     ([forkpty.c L3](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/forkpty.c#L3)).
     The source only recognises WinTin++ by executable path `././tt++` and sets
     an OS string ([main.c L332-L336](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/main.c#L332-L336)),
     and some paths explicitly reject it (e.g. `#suspend`:
     [system.c L159-L166](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/system.c#L159-L166)).
     CI covers only Linux and macOS. [Inference] shell/pty calls make script
     portability testing platform-sensitive, and Windows is out of this repo's
     build/test loop.
   - **Absent:** fixture-based semantics tests, differential tests, translation
     verification, portability reports, and any Lua/PUC Lua harness.

3. **B-060 — matcher prefilters and multi-pattern optimization.**
   - **Ordering and loops.** `ACTION` uses `SORT_PRIORITY`
     ([tables.c L21](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L21)),
     default priority `5` when omitted
     ([data.c L297-L300](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L297-L300)).
     `bsearch_priority_list` orders by ascending priority then ascending
     pattern text (`strcmp`)
     ([data.c L759-L800](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L759-L800)).
     `check_all_actions` is a linear scan; it skips multi-line actions, executes
     the first matching non-multi action, and returns
     ([trigger.c L58-L91](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L58-L91));
     multiline actions run in a separate pass
     ([trigger.c L93-L155](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L93-L155)).
     TODO still lists one-action-per-line as an issue
     ([TODO L452](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/TODO#L452)).
   - **A real prefilter already exists: a required-character bitmask.** On node
     creation action/gag/highlight/prompt/substitute patterns are translated
     from TinTin wildcard syntax (`%1`..`%99`, `%*`, `%d`, ...) into PCRE2,
     compiled once into `node->regex`, and JIT-compiled unconditionally
     ([data.c L210-L222](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L210-L222),
     [regex.c L1054-L1120](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L1054-L1120),
     [regex.c L1312-L1318](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L1312-L1318)).
     During compilation literal characters OR into a 64-bit mask via
     `mask_table`; `mask_table` only assigns bits to `,`, `.`, `0-9`, `A-Z`,
     `a-z` (all other bytes are 0)
     ([tables.c L100-L106](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L100-L106),
     [regex.c L1291-L1295](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L1291-L1295)).
     `check_one_line` computes raw and VT102-stripped masks once per line
     ([parse.c L1486-L1492](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/parse.c#L1486-L1492),
     [regex.c L532-L560](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L532-L560)),
     and `check_one_regex` rejects any node whose required bits are missing
     before calling PCRE2 (`raw_mask` for `~` color-sensitive patterns,
     `txt_mask` otherwise)
     ([regex.c L233-L253](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L233-L253)).
   - **What is absent / gotchas:** this mask checks character presence anywhere
     in the line, not order, a literal prefix index, first-byte dispatch, or
     substring position. There is no multi-pattern engine (no Aho-Corasick /
     `memchr` / batch `pcre2_match` loop); each candidate invokes PCRE2
     separately
     ([regex.c L118](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L118),
     [L148](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L148),
     [L276-L281](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L276-L281)).
     Patterns made only of wildcard tokens, spaces, or punctuation outside
     `, . 0-9 A-Z a-z` get mask 0 and always reach PCRE2. `%i` caseless tokens
     disable mask accumulation for literals after that point
     ([regex.c L1095-L1104](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L1095-L1104),
     [L1292](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L1292)).
     Source observation: the `{...}` grouping branch copies group contents
     without updating the mask
     ([regex.c L960-L987](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L960-L987)),
     reducing prefilter coverage for patterns that put required literals in
     groups [inference]. The internal `#test bli` benchmark shows the intended
     mask guard around per-item `pcre2_match`
     ([misc.c L194-L230](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/misc.c#L194-L230)).

4. **B-062 — alias expansion engine vs script callbacks / fixed-text fast path.**
   - **What exists:** a full text-expansion engine, not callbacks. `#alias`
     stores pattern/body in the priority-sorted `ALIAS` list
     ([tables.c L22](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L22),
     [trigger.c L165-L198](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L165-L198)).
     `parse_input` splits compound input, tries command parsing, then checks
     aliases and executes the substituted body through `script_driver`
     ([parse.c L219-L250](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/parse.c#L219-L250)).
     Script-origin plain command strings are not exempt: `TOKEN_TYPE_STRING`
     calls `parse_input`, and trigger/event/alias bodies are driven through
     `script_driver`
     ([tokenize.c L1064-L1066](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tokenize.c#L1064-L1066),
     [tokenize.c L1306-L1345](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tokenize.c#L1306-L1345));
     verbatim/`#send` paths bypass aliases
     ([parse.c L211-L217](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/parse.c#L211-L217)).
     This contradicts halbarad v1's B-062 premise that aliases are always Lua
     callbacks and script-origin expansion is excluded.
   - **Matching and two expansion branches.** Aliases reuse the mask+anchored
     PCRE2 matcher (compiled with `PCRE2_ANCHORED`,
     [data.c L212-L214](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L212-L214),
     [trigger.c L235-L241](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L235-L241));
     first match in priority/alphabetical order returns
     ([trigger.c L237-L317](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L237-L317)).
     For a literal prefix (`strncmp` plus end-of-line or space boundary),
     trailing text is stored as `%0` (full remainder) and brace-tokenized into
     `%1`..`%99`; if substituting the body leaves it unchanged, the trailing
     arguments are auto-appended with a space (csh-like behavior)
     ([trigger.c L243-L296](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L243-L296)).
     For patterns containing wildcard tokens (`%1` compiles to `(.*?)`, etc.),
     `strncmp` fails and the capture values populated by `REGEX_FLAG_ARG`
     (`%0` is the full match, `%1`.. groups) are substituted into the body
     ([regex.c L1054-L1065](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L1054-L1065),
     [regex.c L198-L210](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/regex.c#L198-L210),
     [trigger.c L298-L303](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L298-L303)).
     That makes `%0` semantics differ between literal and wildcard aliases.
   - **Fixed-text fast path / gotchas:** there is no fixed-text vs callback
     distinction and no literal-name fast table; every alias is compiled and
     matched through PCRE2. Ordering is priority then alphabetical, not
     registration order
     ([data.c L759-L800](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L759-L800)).
     Expansion is recursive through the same `parse_input` pipeline and has no
     cycle check (see lifecycle entry for the warning and stack guards).
     [Inference] if halbarad adds fixed-text alias expansion, TinTin's literal
     branch is the relevant model: prefix + space/end boundary, argument
     tokenization, auto-append when the body has no placeholders, separate
     wildcard/capture branch, and explicit ordering semantics.

5. **B-064 — observability (per-script timing, trigger match counters,
   REPL/eval).**
   - **Debug exists, but is per-list and event-based.** `#debug {list} on|off|log`
     toggles `LIST_FLAG_DEBUG`/`LIST_FLAG_LOG`; `log` writes debug messages only
     into the session's active log file
     ([data.c L1321-L1389](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L1321-L1389),
     [show.c L299-L356](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/show.c#L299-L356),
     [help.c L1207-L1220](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L1207-L1220)).
     Messages are per-hit traces such as `#DEBUG ACTION {pattern}` and
     `#DEBUG ALIAS {pattern} {args}`
     ([trigger.c L77](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L77),
     [L305](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L305));
     `#line debug {cmd}` enables debug level around one nested execution
     ([line.c L187-L205](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/line.c#L187-L205)).
     There are no hit counters or timestamps on these messages.
   - **Timing is whole-command or whole-process.** `#line benchmark {cmd}`
     measures one nested `script_driver` call in microseconds with `utime()`
     ([line.c L112-L134](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/line.c#L112-L134),
     [help.c L2568-L2569](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L2568-L2569)).
     `#info cpu` shows process-wide mainloop section timers only: Update Input,
     Sessions, Delays, Daemon, Chat, Port, Tickers, Paths, Packet Patcher,
     Terminal, Time Events, Memory, and Stall Program
     ([tables.c L887-L902](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L887-L902),
     [update.c L25-L38](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/update.c#L25-L38),
     [L129-L261](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/update.c#L129-L261),
     [L1304-L1356](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/update.c#L1304-L1356)).
     There are no action/alias/trigger/script timer categories and no
     per-script breakdown.
   - **Introspection gives current state, not statistics.** `#info` with no
     argument lists per-list entry counts and flags
     ([data.c L1401-L1418](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L1401-L1418));
     `#info {list} list|save` dumps nodes including remaining `shots`
     ([data.c L1445-L1472](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L1445-L1472));
     `#info matches` prints only the current regex capture arguments `gtd->cmds`
     ([data.c L1619-L1637](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L1619-L1637));
     `#info stack` dumps the debug call stack and `#info tokenizer` shows the
     current script-stack frame's list type, local variable count, and script text
     ([data.c L1839-L1842](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L1839-L1842),
     [L1882-L1893](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L1882-L1893),
     [debug.c L111-L122](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/debug.c#L111-L122)).
     Nodes have no match-count field; `shots` is only remaining one-/multi-shot
     firing count
     ([trigger.c L81](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L81),
     [L121](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L121)).
   - **REPL/eval:** the normal input loop is itself a command-language REPL,
     feeding each line to `script_driver` (or `parse_input` under child lock)
     ([input.c L160-L167](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/input.c#L160-L167)).
     There is no `#eval`/`#repl` command in the command table
     ([command.c L255-L350](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/command.c#L255-L350)).
     Closest pieces are `#math {var} {expr}` (stores result in a variable,
     [help.c L3609-L3615](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L3609-L3615)),
     `#line substitute`/`capture`, `#parse` (character iteration, not eval,
     [help.c L3908-L3917](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L3908-L3917)),
     and internal `#test` ([misc.c L164-L370](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/misc.c#L164-L370)).
     [Inference] per-script attribution is impossible because load records carry
     no script/file identity (see lifecycle entry), and there is no script error
     counter or quarantine mechanism.

6. **B-096 — scripted completion providers / slash-command completion.**
   - The 2026-12-17 completion entry already covers word-prefix matching,
     `#tab`/`#untab`, the four hardcoded sources, `#cursor tab`, and the lack of
     any completion callback/provider API. Gap-fill: built-in command names live
     only in the static `command_table`
     ([command.c L255-L350](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/command.c#L255-L350));
     `#commands` merely prints that table to scrollback for layout/search
     ([command.c L21-L74](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/command.c#L21-L74)).
     `cursor_tab_add` scans only `LIST_TAB`, not `command_table`
     ([cursor.c L2515-L2564](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/cursor.c#L2515-L2564)),
     and `cursor_tab_forward` tries sources in fixed order
     LIST → SCROLLBACK → INPUT → DICTIONARY
     ([cursor.c L2837-L2855](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/cursor.c#L2837-L2855)).
     There is no command-position/first-word completer, no per-command argument
     completion, and no slash/hash-prefixed command source; `#tab {#action}`
     would act only as a literal word candidate. The static
     `suggestion_table` (11 old-command mappings such as `trigger` → `action`)
     is error-time suggestion only, not completion
     ([tables.c L61-L75](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L61-L75),
     [parse.c L489-L517](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/parse.c#L489-L517)).
   - Provider mechanics are entirely absent: fixed source order, alphabetical
     `TAB` storage (`SORT_ALPHA`,
     [tables.c L39](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L39)),
     and no timeout, priority, lock, or fallback policy beyond the source order
     in `cursor_tab_forward`. The practical equivalent remains script-maintained
     literal `#tab` entries plus optional Tab macro rebinding (see completion
     entry); TinTin offers no hook to dispatch completion per first word or
     block on an async provider. [Inference] for B-096, TinTin only demonstrates
     that a script-maintained word list is sufficient for static keyword
     completion but gives no model for slash-command sources, provider
     timeouts, or priority/locking.

### 2026-12-21 — Queued scripting coverage

Re-checked source at [`f640973`](https://github.com/scandum/tintin/tree/f640973a11e6012dfcb5d27d25cc876618ea7c00) (2.02.62, upstream HEAD) and the built-in help text; source inspection only. Gap-fills B-066, B-067, B-068, B-082, B-093, B-095 from [backlog.md](../plan/backlog.md). The 2026-12-21 lifecycle and deferred follow-ups entries above already cover `#read`/`#write` provenance, deletion commands, class save/load, and session list teardown. Correction to the lifecycle entry: `CLASS CLEAR`/`CLASS LOAD` are dispatched internally but are **not registerable events** in 2.02.62 (see 3). All links below are at `f640973`.

1. **B-066 — reload/unload after the source file is deleted or moved.**
   - **What exists:** no script identity or stored source path. `#read` reopens the path per call; a missing path fires `READ ERROR` and prints `#READ {file}: FILE NOT FOUND.` then returns ([files.c L20-L41](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L20-L41)); a completed read fires `READ FILE {filename}` ([files.c L386-L387](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/files.c#L386-L387)). Definitions merge/overwrite by key with no file→node provenance (lifecycle entry).
   - **In-memory alternative:** a class name plus explicit snapshot. `#class {name} save` serializes class-tagged entries into `node->data` via `open_memstream` ([class.c L491-L525](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L491-L525)); `#class {name} load` reads that buffer with `fmemopen`/`read_file`, never touching disk ([class.c L412-L441](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L412-L441)). `#class {name} read {file}` still calls disk `#read` ([class.c L480-L489](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L480-L489)).
   - **Lacks/gotchas:** the snapshot survives a deleted/moved source only in memory: `#class kill` frees `node->data` ([data.c L410-L416](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L410-L416)), process exit drops it, and `#write`/`#class write` do not persist snapshots. New sessions created from `gts` copy snapshot bytes ([data.c L102-L107](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L102-L107)), still per-process. `#class load` passes the class name as `read_file`'s filename, so `READ FILE` reports the class name, not a path; it also does not clear first (lifecycle). No `#unread`/`#unload`, no snapshot fallback when `#read`/`#class read` fails, and no recorded origin/checksum to detect a moved or stale file.

2. **B-067 — GMCP module/support ownership.**
   - **No GMCP protocol layer.** `src/` and `docs/` contain no `Core.Hello`/`Core.Supports.Set|Add|Remove` or module registry; `#line` has `MSDP` but no `GMCP` encoder ([line.c L25-L46](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/line.c#L25-L46)). The client registers only a receive handler for `IAC SB GMCP` ([telopt_client.c L77](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/telopt_client.c#L77)). The telopt table marks GMCP `TEL_N` (want=0) with `ANNOUNCE_WILL` used by server-side `#port` code, not the client ([tables.c L1312](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L1312), [telopt_server.c L180-L196](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/telopt_server.c#L180-L196)). Incoming `IAC WILL GMCP` hits the generic WILL branch: it sends `DONT` when no `IAC WILL GMCP` event/`CATCH` handler exists, and sends no reply when one consumes it ([telopt_client.c L416-L435](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/telopt_client.c#L416-L435)). `#send` expands `\xHH` escapes ([substitute.c L2054-L2061](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/substitute.c#L2054-L2061)) and writes bare bytes with no GMCP framing/IAC-escaping helpers ([misc.c L140-L150](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/misc.c#L140-L150), [parse.c L1403-L1437](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/parse.c#L1403-L1437)). [inference] scripts must hand-roll negotiation/`Core.*` messages with raw `#send`, or rely on servers sending unsolicited GMCP.
   - **Receive events:** `client_recv_sb_gmcp` tokenizes module/JSON-ish payload into brace data and dispatches `IAC SB GMCP` (%0 module, %1 braced data, %2 raw escaped JSON) and `IAC SB GMCP <MODULE> IAC SE` (%1 data, %2 plain data; %0 also parsed data) ([telopt_client.c L1742-L1752](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/telopt_client.c#L1742-L1752), [L2021-L2025](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/telopt_client.c#L2021-L2025), [help.c L1793-L1794](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L1793-L1794)). The `IAC ` event-table prefix allows exact module events to register via prefix lookup ([tables.c L930](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L930), [tables.c L1732-L1763](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L1732-L1763)). Nothing stores modules automatically; one node exists per event name (redefinition overwrites, last wins).
   - **Lacks/gotchas:** no module ownership, refcount, ready flag, or generation tracking. Unloading a class, killing a session, or reloading emits no `Core.Supports.Remove`/`Set`; reload only overwrites handlers, leaving stale server module declarations unless the script sends raw Remove/Set itself. TODO flags GMCP > buffer and malformed-brace handling issues ([TODO L151](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/TODO#L151), [TODO L161](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/TODO#L161)).

3. **B-068 — on_unload / per-script teardown hook.**
   - **Closest mechanism / correction:** a class is the only unload unit (lifecycle entry), but `event_table` lists only `CLASS ACTIVATED`, `CLASS CREATED`, `CLASS DEACTIVATED`, `CLASS DESTROYED` ([tables.c L909-L912](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L909-L912)). `class.c` dispatches `CLASS CLEAR` and `CLASS LOAD` ([class.c L159-L160](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L159-L160), [L436-L437](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L436-L437)) and help lists them with an underscore typo ([help.c L1628-L1631](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L1628-L1631)), but `#event` rejects names not found by `bsearch_event_table` ([event.c L72-L95](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/event.c#L72-L95), [tables.c L1732-L1763](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L1732-L1763)), so `#event {CLASS CLEAR}`/`{CLASS LOAD}` fail `IS NOT AN EXISTING EVENT` in 2.02.62; the lifecycle entry overstates them as hooks. `#event {CLASS DESTROYED}` and `{CLASS DESTROYED <name>}` do work.
   - **Teardown order:** `#class kill`/`#kill class` removes the class node and calls `destroy_class` before freeing `node->data` ([class.c L385-L410](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L385-L410), [data.c L401-L416](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L401-L416)): `clear_class` (attempts unregisterable `CLASS CLEAR`, then deletes all class-tagged entries), `class_close` if open (`CLASS DEACTIVATED` + parent `CLASS ACTIVATED`), then `CLASS DESTROYED` ([class.c L155-L192](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L155-L192), [L234-L279](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/class.c#L234-L279)). A `CLASS DESTROYED` handler defined inside the dying class is already deleted and never fires; it must be unclassed or in another live class.
   - **Errors/reload:** event bodies run via `script_driver` with no error boundary or rollback; failures print and deletion continues ([event.c L225](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/event.c#L225)). There is no per-`#unaction`/`#kill` hook, only class/session teardown; `#class clear` keeps the class and snapshot and only attempts the unregisterable `CLASS CLEAR`, while `#class load` does not clear first (lifecycle entry). [inference] emulate on_unload with an unclassed `#event {CLASS DESTROYED <name>}` handler that cleans external state after the class's own definitions are gone.

4. **B-082 — inspect/clear script globals or variables.**
   - **Inspection:** no Lua/VM globals; variables are a per-session nested list (`LIST_FLAG_NEST`, [tables.c L42](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L42)). `#variable` with no arg show-lists all roots; `#variable {name}` resolves an exact/nested path via `search_nest_node_path` and recursively renders via `view_nest_node`; fallback `show_node_with_wild` scans root entries ([variable.c L18-L51](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/variable.c#L18-L51), [nest.c L762-L775](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/nest.c#L762-L775)). `#local` lists/dumps current-frame locals ([variable.c L111-L147](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/variable.c#L111-L147)). `#info {variable} list` dumps root `arg1`..`arg4`/class/shots; `save` copies those fields plus a nest count into `$info[VARIABLES][n]`, not the nested subtree ([data.c L1451-L1470](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L1451-L1470)). `VARIABLE UPDATE`/`VARIABLE UPDATED` events expose name/value/path ([help.c L1813-L1814](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L1813-L1814), [nest.c L1142-L1145](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/nest.c#L1142-L1145), [L1021-L1030](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/nest.c#L1021-L1030)).
   - **Output limits/secrets:** none. `show_list`/`show_node` print every entry directly with no pagination, cap, truncation, or redaction; `#message variable off`/`#config message off` only gates `show_message` confirmations, not listing output ([show.c L116-L144](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/show.c#L116-L144), [data.c L901-L913](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L901-L913)). No secret marker/redaction; values also reach `VARIABLE UPDATE` events and plaintext `#write` for classless variables (lifecycle entry). Wildcards match root names, not arbitrary nested paths.
   - **Clearing:** `#unvariable`/`#unvar` takes multiple args, deletes an exact nested path else wildcard-matches the final segment ([variable.c L86-L109](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/variable.c#L86-L109), [nest.c L290-L365](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/nest.c#L290-L365)); deleting a parent frees its nested tree ([data.c L428-L435](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L428-L435)). `#unlocal` clears frame locals. `#kill variable` clears the session's variable list; `#kill all` clears every non-hidden list except `PATHDIR` ([data.c L1088-L1131](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L1088-L1131)). Per-session only; no VM-wide/all-session clear (`#all` skips `gts`, and local frame roots are untouched by `#kill variable`).

5. **B-093 — connection lifecycle and GMCP-unready hooks.**
   - **Hooks/order:** `SESSION CREATED` (%0 name %1 host %2 ip %3 port %4 file) fires after successful connect and optional session-file read, followed by `SESSION CONNECTED` (same args) only for connected non-`#run` sessions ([session.c L530-L545](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/session.c#L530-L545)). Switching active sessions fires `SESSION DEACTIVATED`/`SESSION ACTIVATED` ([session.c L329-L340](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/session.c#L329-L340), [help.c L1756-L1761](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L1756-L1761)). Transport EOF (`read` <= 0) or socket/write error marks `LINKLOST` and calls `cleanup_session` ([net.c L373-L405](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/net.c#L373-L405), [update.c L428-L458](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/update.c#L428-L458), [net.c L357-L362](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/net.c#L357-L362)).
   - **Disconnect/destroy order:** `cleanup_session` sets `CLOSED` and unlinks first ([session.c L646-L653](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/session.c#L646-L653)); for connected sessions it clears `CONNECTED`, emits `GAG SESSION DESTROYED` and (unless `#run`) `SESSION DISCONNECTED`; `#port` sessions run `port_uninitialize`; failed connects emit `SESSION TIMED OUT`; then `SESSION DESTROYED` (all 4 args name/host/ip/port) and active-session fallback ([session.c L693-L726](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/session.c#L693-L726)). Lists are freed later in `memory_update` ([update.c L1094-L1105](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/update.c#L1094-L1105)). `#zap` uses this path; the documented `#event {SESSION DISCONNECTED} {#gts #delay 10 #ses %0 ...}` recipe works because `#gts` resolves the session name ([help.c L4652-L4655](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L4652-L4655), [parse.c L462-L474](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/parse.c#L462-L474)).
   - **Ownership gotcha:** `check_all_events` with a non-NULL session searches only that session and returns after the first match ([event.c L170-L181](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/event.c#L170-L181), [L229-L241](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/event.c#L229-L241)). New sessions copy `gts`'s event list at creation (lifecycle entry), so a handler added to `gts` later does not reach existing sessions.
   - **GMCP-unready analog:** absent. No `is_ready`, `gmcp.on_unready`, or `Core.Supports` acknowledgement/handshake state. Nearest signals are `CATCH`-able `IAC WILL/DO GMCP` events ([telopt_client.c L416-L458](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/telopt_client.c#L416-L458)) and module `IAC SB GMCP` events; no separate GMCP teardown beyond session disconnect/destroy or `IAC WONT/DONT` events ([telopt_client.c L460-L468](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/telopt_client.c#L460-L468)). [inference] treating the first module event as "GMCP ready" is script convention.

6. **B-095 — timers while disconnected.**
   - **Timer model:** `#delay` uses per-session `LIST_DELAY`; named `#delay {name} ...` creates a one-shot ticker (`shots = 1`); `#ticker`/`#tick` use per-session `LIST_TICKER` ([trigger.c L482-L552](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L482-L552), [L1203-L1245](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/trigger.c#L1203-L1245), [tables.c L27-L41](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L27-L41)). Delays fire every ~0.01 s, tickers every ~0.1 s ([help.c L1244-L1248](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L1244-L1248), [help.c L5054-L5058](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L5054-L5058)). `delay_update`/`tick_update` iterate every linked session with no `SES_FLAG_CONNECTED` check ([update.c L973-L1000](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/update.c#L973-L1000), [L907-L957](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/update.c#L907-L957)).
   - **Disconnect behavior:** no disconnected-but-alive/paused session; `cleanup_session` unlinks immediately and disposal frees its lists on the next `memory_update` (~0.1 s), so its timers never fire after disconnect. No pause/resume or offline queue. Connected-but-inactive sessions and `gts` keep ticking; only destroyed sessions stop.
   - **Gotchas:** `tick_update` skips ordinary `gts` tickers (`shots == 0`), matching "Tickers don't work in the startup session", but unnamed delays and one-shot named delays in `gts` do fire ([update.c L922-L925](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/update.c#L922-L925), [help.c L5058](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L5058), [help.c L4652-L4655](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/help.c#L4652-L4655)). New sessions copy `gts` tickers with timestamps reset to connect-time + interval ([data.c L110-L116](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/data.c#L110-L116)); `DELAY` lacks `INHERIT`, so delays are not copied ([tables.c L27](https://github.com/scandum/tintin/blob/f640973a11e6012dfcb5d27d25cc876618ea7c00/src/tables.c#L27)). Use `#gts #delay ...` for reconnect/relog timers, not `#gts #ticker` (silently never fires); dying-session timers are not transferred, and unnamed delays are not class-tagged (lifecycle entry).
