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
