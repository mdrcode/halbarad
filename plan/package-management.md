# Package Management

**Status:** v1 multi-script package support implemented (manifest now also supports top-level runtime shell settings); runtime states and B-114 conflict policy landed; user-config package settings/startup-explicit loading landed; schema validation temporarily removed; remaining test coverage tracked by B-122
**Branch:** `feat/package-management`  
**Crates:** `halbarad-package` (storage/Git/registry); `halbarad-script` (`ScriptedEngine` owns the embedded package runtime)
**Related:** `plan/backlog.md` B-058, B-119, B-122, `plan/user-state.md`,
`plan/architecture.md`, `helpdocs/scripting.md`,
`plan/archive/scripting-design-v1.md`,
`plan/archive/scripting-ecosystem-compat.md`

## Goal

Make sharing and installing Halbarad Luau packages feel like a native,
git-native extension of the client:

- A package is a self-contained Git repository at its source root (or an
  explicitly registered local directory).
- Users refer to packages with a Git URI conceptually, not by uploading files
  to a central registry.
- Halbarad resolves package references, fetches HTTPS Git sources through the
  system Git configuration, locks exact revisions, verifies/materializes them
  safely, loads them into the script runtime, and supports explicit update
  checks.
- Installed state is reproducible from a lockfile and survives offline.
- Updating is explicit and reviewable; checking for updates never silently
  changes what is loaded.
- Third-party packages are untrusted input by default; the user's installed and
  configured Git is trusted as the transport and policy authority.

The experience should make Git the distribution database and keep Halbarad's
own layer focused on package semantics: manifest, lockfile, content store, update
detection, trust, and script loading.

## New-user walkthrough

Design-target flow using provisional command/state names. This is not
implemented behavior yet; it captures the intended user experience.

1. **First launch.** The user installs Halbarad and starts it with no packages.
   `/packages` shows an empty state:

   ```text
   No packages installed.
   Add a package with: /packages add <git-url>
   ```

   No Halbarad account, central package service, or Git repository of their own
   is required. They get a package URL from a friend, README, or website.

2. **Adding a package.** The user copies a full Git URL and runs:

   ```text
   /packages add https://github.com/acme/mume-tools.git
   ```

   They do not choose a branch, tag, or commit. Halbarad resolves the remote
   default branch once, fetches it, materializes the exact commit into the
   immutable store, finds and validates `halbarad-package.toml`, records the
   full URL and commit in the local lockfile, and loads the entry script. The
   current Luau host exposes no external capabilities, so no permission prompt
   is needed.

   `/packages` then shows `mume-tools installed`; the user never sees a lockfile,
   checkout directory, or Git command.

3. **Restarting and going offline.** On restart, installed packages remain
   registered in the lockfile but do not load automatically. Explicitly load a
   package with `/packages load <alias>`; no network access is required to load
   it from the locally locked commit in the immutable store.

4. **Checking for an upstream update.** The user runs `/packages check
   mume-tools` (there are no automatic checks in v1). It performs a read-only
   remote check and can report:

   ```text
   Update available: mume-tools (abc1234 → def5678)
   Run /packages update mume-tools to apply.
   ```

   It changes nothing: no lock write, no reload.

5. **Applying an update explicitly.** `/packages update mume-tools` re-resolves
   the remote default branch at that moment, fetches and validates the new
   commit, and shows user-visible changes. If future capability-bearing APIs
   declare expanded permissions, it asks for approval again. Failure before the
   storage commit leaves the previous locked commit active and reports why.
   Success atomically switches lock/store state and reloads the package; if
   script loading then fails, the new commit remains locked and the failure is
   reported. There is no automatic update or forwarding.

6. **Adding a private repository.** Halbarad delegates HTTPS authentication to
   the user's installed and configured Git: a private URL may work when that
   Git's configured credential helpers supply usable credentials. Halbarad
   never prompts for, displays, or stores credentials. If configured Git auth
   fails, it explains:

   ```text
   Repository requires authentication that this Git installation could not
   satisfy.
   Halbarad does not store credentials.
   Clone it locally with your Git client, then add the checkout as a local package.
   ```

   The user clones with their own tooling, then runs:

   ```text
   /packages add-local ~/code/private-tools
   ```

   Halbarad validates the checkout manifest and loads it. It appears as
   `private-tools local ~/code/private-tools`. It is recorded as a local
   entry in the global lockfile (path, no locked commit). Halbarad does not
   fetch, pull, push, or notify updates for it; the user updates the clone with
   their own Git tooling and
   explicitly reloads it with `/packages reload private-tools`. A missing path
   or broken manifest fails visibly and is never silently replaced.

7. **Developing a package locally.** A developer registers a checkout with:

   ```text
   /packages add-local ~/code/mume-tools
   ```

   The package list marks it `local`. Explicit reload revalidates the working
   tree and applies the package's script units sequentially in manifest order; a
   failed unit stops processing and leaves earlier changes applied. Once
   capability-bearing APIs exist,
   capability expansion requires re-approval. Local code is never committed or
   pushed automatically. Local overrides of published packages are deferred in
   v1; to replace one, the user runs `/reset`, then `/packages remove <alias>`,
   then `add-local`.

8. **Removing a package.** `/packages remove private-tools` removes its lock or
   local registration and succeeds only when the script VM is clean. If scripts
   are loaded, Halbarad tells the user to run `/reset` first. Cached package files
   may remain on disk; they are not automatically deleted.

### What the new user never deals with

For normal use:

- no branch/tag/commit selection;
- no manual lockfile editing or merge conflicts;
- no rebase/pull/detached-HEAD states;
- no credentials stored in Halbarad;
- no automatic package installation from server/GMCP content;
- no silent upstream changes;
- no automatic store garbage collection or cleanup promises.

Private repositories work through the user's configured Git HTTPS auth when
available; if that isn't set up, the outside-the-pit path is to clone them with
their own Git client and add the checkout as an explicit local package.

## Decisions (current)

Accepted direction as of 2026-12-26:

1. **No central repository or client-resolved index.** Users add published
   packages by giving a complete Git source URL. Halbarad does not resolve
   registry names, host shorthands, or short aliases. Human-maintained
   docs/lists may suggest URLs, but they are not consulted at runtime and do not
   participate in resolution. Source URLs supplied to `add` are credential-free
   HTTPS; authentication and transport are handled by the user's installed Git
   configuration (decision 14). `add-local` remains the escape hatch when Git
   auth is unavailable or the source is private or unusual (decision 5).
2. **One installation-global lockfile is authoritative.** Halbarad owns and
   atomically rewrites `<data>/packages.toml` (layout in decision 13); users do
   not hand-edit it. It records all installed packages for the current
   installation: published entries (alias, exact HTTPS source, resolved commit)
   and local entries (alias, checkout path). Keep it free of credentials and
   absolute store paths; local checkout paths appear only in local entries.
   Source/config files do not declare a package inventory in v1; package
   installation is installation-global and backed up with app home.
3. **Default branch selects; commits are truth.** In v1, `add` and explicit
   `update` resolve the remote default branch once to a full commit SHA; the
   lockfile stores that commit. Startup, restore, check, reconnect, and script
   load never re-resolve or advance the ref. Users are not required to
   understand branches, tags, or commits for normal use. Explicit tag/branch/commit
   selectors, semver constraints, and abbreviated revisions are deferred.
4. **Never update or forward automatically.** Update checks only observe and
   notify (old → new commit). They never
   mutate config, lockfile, store materialization, or loaded scripts. Only an
   explicit user `update` resolves refs and switches commits. There is no
   auto-update policy. v1 has manual `/packages check` only; automatic
   startup/periodic checks are deferred. A failed update leaves the previous
   locked commit active; check results are advisory on stale facts, so
   `update` re-resolves at apply time and reports the actual commit change.
5. **Support published Git sources and explicit local packages.** Published
   packages use full URL → locked commit → immutable store → lockfile. A local
   package is a local-section entry in the global lockfile pointing at a
   checkout (for private repos cloned manually or local development). Local
   packages load directly from the mutable working tree, including uncommitted
   edits, are never copied into the immutable store or commit-locked, and are
   visibly marked `local`. Local overrides of published packages are deferred;
   use `add-local` (and remove the published entry first if the alias
   conflicts). No permission prompt applies while the Luau host exposes no
   external capabilities; capability approval will apply when those APIs are
   introduced. A local source is never silently substituted for a published
   source (or vice versa). Halbarad never asks for or stores credentials.
6. **Pit of success for users who do not know Git.** Normal add/update/remove
   workflows must never require Git concepts, commands, or manual file/state
   maintenance. Halbarad handles URL normalization, default ref resolution,
   fetching, commit pinning, lockfile maintenance, validation, and atomic
   registry switching; the user sees package names, sources, states, and
   plain-language next actions. No merge/rebase conflicts, detached-HEAD states,
   worktree management, or hand-edited lockfiles. Failed script loads are
   reported without automatic storage rollback; the committed registration is
   left in place for explicit retry or removal. Technical details remain
   available on demand, and missing Git/auth setup produces actionable
   guidance.
7. **v1 packages live at the source root.** No subdirectory/monorepo package
  selector: no `?subdir=`/`subdir` field in references, manifest, lockfile, or
  store keys. The manifest must exist at the repository/checkout root;
   otherwise `add` fails with a clear message. Multi-package monorepos and
   subdirectory packages are deferred.
8. **Packages are script units; VM lifecycle is explicit.** A v1 package
   declares an ordered, non-empty list of root scripts, each loaded as an
   individual script unit in the shared VM. Script reloads are atomic at
   registration level. `/scripts` is list/load/
   reload only; `/reset` is the top-level VM clear preserving connection;
   `/packages remove` removes the registry entry and detaches package identity
   from loaded scripts while leaving them loaded until `/reset`. `/scripts rebuild`,
   `/scripts reset`, `/packages restore`, and `/packages dev` overrides are not
   in v1.
9. **v1 scope stays minimal.** Packages are self-contained by default in v1:
   no transitive dependency resolution or dependency graph in the lockfile.
   One shared script runtime/VM is used; no per-package VM or module loader.
   Lifecycle hooks are deferred. Update checks are manual `/packages check`
   only; automatic update checks/notices and persistent check caches are
   deferred.
10. **V1 source inputs are HTTPS-only default-branch URLs.** Normalize standard
    HTTPS Git URLs (GitHub and other hosts; trailing `/` and `.git` accepted) to
    a bare Git object source, resolve the remote default branch once, and lock
    the commit. Input syntax rejects SSH, `file://`, plain `http://`, `git://`,
    remote helpers, query/fragment selectors, host shorthand, and
    credential-bearing URLs. Actual transport config, URL rewrites, and
    credential helpers are delegated to the installed Git (decision 14).
    Private or unusual sources can use `add-local` after the user clones them
    with their own tools.
11. **V1 Git backend is system Git CLI.** Use a narrow `GitBackend`
    boundary with strict argv, no shell, bounded async timeouts, captured stderr,
    and non-interactive process behavior (no TTY, closed stdin,
    `GIT_TERMINAL_PROMPT=0`). Validate input URLs and let the installed Git own
    transport, TLS/proxy/CA, URL rewrites, credential helpers, hooks, and normal
    config; do not inject blanket safety/protocol overrides. Materialize
    committed trees with a local Git checkout from the shared bare mirror into
    a staging directory, following the normal Git checkout semantics and
    precedent used by Cargo and uv. Keep an embedded `gix` backend out of v1.
12. **No package version label in v1.** Manifests have no `version` field and
    Halbarad does not derive or display semantic package versions. Identity is
    alias + source + locked commit (or canonical local path for local packages);
    display uses source/commit. Git tags, semver labels, and version-based
    update notes are deferred.
13. **`packages.toml` is minimal.** `[git."<alias>"]` entries carry declared
    canonical HTTPS `source` and full lowercase `commit`; `[local."<alias>"]`
    entries carry absolute `path`. Aliases share one namespace across sections.
    No manifest fields or derived state are stored; writes are generated,
    stable-sorted, and atomic. Unknown fields are currently ignored while schema
    validation is deferred.
14. **Git delegation principle.** Halbarad uses the user's system `git`
    executable and defers as much as possible to that instance's configuration,
    policy, and behavior. Git owns transport, auth, network/TLS, ref resolution,
    URL rewrites, hooks, and normal user config; Halbarad only enforces source
    input syntax, package identity, checkout materialization into the immutable
    store, non-interactive/timeout process bounds, and atomic state.
    Lockfiles record the declared canonical source, never Git's effective
    rewritten URL or machine-local transport settings. Future signature policy
    uses Git's configured verification (`verify-commit`/`verify-tag`) rather
    than a custom crypto/keyring implementation.
15. **Fail fast rather than self-heal.** Unexpected package state is reported
    with the offending path and a clear next action; Halbarad does not
    automatically repair, retry, or delete immutable store entries, incomplete
    mirrors, registry state, or leftover temporary artifacts. Package
    mutations take one installation-wide advisory lock with try-lock semantics
    and fail immediately if another Halbarad process holds it; mutations
    reload the registry under the lock and fail if it changed outside this
    process. Startup, resolve, and check paths stay lock-free. Failed
    explicit updates report the error and leave committed storage in place; there
    is no automatic rollback.

## Research findings

### Direct Git source managers

- **Nix flakes** declare inputs as Git references such as
  `github:nixos/nixpkgs?ref=nixos-unstable`, then record exact revisions and
  content hashes in `flake.lock`. Inputs can be overridden with `follows`;
  aliases like `nixpkgs` live in a Git-backed flake registry. Strong
  reproducibility, but recursive inputs are eager and `follows` is verbose.
  <https://nix.dev/concepts/flakes.html>
- **Cargo** supports Git dependencies with `branch`, `tag`, or `rev`.
  `Cargo.lock` pins the exact commit; applications commit the lockfile, and
  branch dependencies stay at the locked commit until an explicit update.
  <https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html>
  <https://doc.rust-lang.org/cargo/guide/cargo-toml-vs-cargo-lock.html>
- **uv** locks Git dependencies to commit SHAs and prefers the locked commit
  even when the manifest names a branch, unless an update is requested.
  <https://docs.astral.sh/uv/concepts/projects/sync>
- **lazy.nvim** supports commit, branch, tag, and semver plugin specs, writes
  installed revisions to `lazy-lock.json` after updates, supports restore to a
  lockfile, and can check for updates in the background.
  <https://lazy.folke.io/usage/lockfile>
  <https://lazy.folke.io/usage>
- **vim-plug** offers `:PlugSnapshot` to write a restoreable plugin snapshot;
  it is manual rather than an always-on lockfile.
  <https://shyr.io/blog/vim-plugin-lockfile>
- **sheldon** (Rust shell plugin manager) uses TOML config with `github`, `gist`,
  or generic `git` sources plus `branch`/`tag`/`rev`, optional submodules and
  private repos. `sheldon lock` installs/verifies sources and generates a lock
  file; `--update` and `--reinstall` are explicit. It separates config and data
  directories and supports local plugins.
  <https://github.com/rossmacarthur/sheldon>
- **straight.el** clones packages directly from Git, describes build/load
  behavior with recipes, and has explicit freeze/version lockfiles so state is
  defined by config + lockfile.
  <https://github.com/radian-software/straight.el>
- **mise/asdf-style plugin managers** install plugins from Git URLs with an
  optional `#<ref>`, list outdated plugins by checking the Git remote, and
  update plugin code explicitly. Local linked plugins are skipped.
  <https://mise.jdx.dev/plugin-usage.html>
  <https://mise.jdx.dev/cli/plugins/ls.html>
- **zinit** supports Git updates per plugin or all at once, including an
  explicit hard-reset mode; its model is convenient but less lockfile-centric.
  <https://github.com/zdharma-continuum/zinit>

### Git meta-repositories and indexes

- **Homebrew taps** are third-party Git repositories. `brew tap user/repo`
  assumes `homebrew-<repo>` on GitHub, while a two-argument form accepts any Git
  URL; `brew update` updates taps. Tapping is separate from trusting an item:
  fully qualified installs or `brew trust` control trust, and code runs with
  user privileges. Duplicate names require qualification.
  <https://docs.brew.sh/Taps>
- **pesde** (Luau package manager) supports Git dependencies with a repo URL,
  revision, and optional monorepo `path`; its package indices are themselves
  Git repositories declared in `[indices]`. `pesde.lock` records exact resolved
  versions/targets and dependency graph; local path dependencies are supported
  for development.
  <https://docs.pesde.dev/guides/dependencies>
  <https://docs.pesde.dev/guides/self-hosting-registries>
  <https://docs.pesde.dev/reference/manifest>
- The useful distinction is **source** (the Git repo containing code) vs
  **index/catalog** (optional curated discovery metadata). A central index is
  not required for installation if users can name a Git source; an index can be
  added later using the same Git machinery.

### Fish shell plugin managers (low-friction benchmark)

Fish has multiple small plugin managers for small utility scripts, making it a
good test of whether package UX adds unnecessary ceremony.

- **Fisher 5** (released 2026-12-21) is the current low-friction benchmark:
  - `fish_plugins` is a single plain-text file at `~/.config/fish/fish_plugins`.
    Each line is what you would type after `fisher install`:
    `owner/repo`, `host/owner/repo`, `owner/repo//subdir`, `@tag|branch|commit`,
    or a local directory.
  - No version means latest default-branch commit; `@version` pins a tag,
    branch, or committish. If every plugin is pinned to a commit,
    `fish_plugins` works as a lockfile and reproduces the same code on another
    machine.
  - `fisher install`/`remove` rewrite `fish_plugins`; users can edit the file
    directly and run `fisher update`. `fisher update` updates one or all
    plugins; a pinned plugin stays pinned.
  - Plugins are downloaded in parallel and installed where Fish already looks.
    Fisher uses host archive downloads (GitHub/GitLab/Codeberg/SourceHut/Gitea
    tarballs) rather than cloning full repos; private repos use a `.netrc`
    personal access token, not general Git credentials.
  - Output is optimized for humans: one line per plugin with status
    (`installed`/`updated`/`removed`/`unchanged`/`failed`), commit SHA, and
    functions gained/lost. Failures come last, leave the old plugin intact, and
    continue other plugins; failure lines include the URL and HTTP/curl reason.
  - Ownership is tracked outside dotfiles in `fisher_records`. Fisher refuses to
    overwrite files it does not own, names the owning plugin on collision, and
    accepts identical files.
  - Plugins are convention-based directories (`functions`, `conf.d`,
    `completions`, `themes`) with no manifest; versions are Git tags/branches;
    `install`/`update`/`uninstall` events provide lifecycle hooks.
  <https://github.com/jorgebucaran/fisher>
  <https://github.com/jorgebucaran/fisher/releases/tag/5.0.0>
- **Oh My Fish (`omf`)** is a framework plus package manager:
  - Installs by name, `user/repo`, or URL; maintains Git-backed package
    repositories (`omf repositories add`) with an official `packages-main` repo;
    `omf search` searches that index.
  - `$OMF_CONFIG/bundle` is a plain list of installed packages/themes kept in
    dotfiles; `omf install` with no args installs missing bundle entries, but
    removing a line from `bundle` does not uninstall the package.
  - Packages have convention directories plus `install`/`update`/`uninstall`
    hooks and lifecycle events; there is no lockfile/commit pinning, and `omf
    update` tracks latest. The README now warns it has been unmaintained for
    years.
  <https://github.com/oh-my-fish/oh-my-fish>
  <https://github.com/oh-my-fish/oh-my-fish/blob/master/docs/en-US/Packages.md>
- **Fundle** is a minimalist Vundle-inspired manager:
  - Declares plugins inline in `config.fish` with
    `fundle plugin 'owner/repo'`, optional `@tag`, `--url`, `--path`, and
    `#commit-ish`; actual installs/updates use `git clone`/`git pull` into
    `~/.config/fish/fundle`.
  - Commands are tiny: `fundle init`, `install`, `update`, `list`, `clean`,
    `self-update`. Dependencies are declared by calling `fundle plugin` inside a
    plugin's `init.fish`, which fundle discovers during install.
  - No manifest or lockfile; updates track the selected branch (default
    `master`); conflicts/ownership are simpler than Fisher.
  <https://github.com/danhper/fundle>

Lessons for Halbarad:

- **A tiny human-editable source of truth wins.** Users should be able to add a
  package by typing one line in config or one command; generated lock state
  should not require manual babysitting.
- **Shorthand is convenient but ambiguous.** `owner/repo//subdir@ref` is low
  friction for simple Fish plugins, but requires implicit host expansion and
  shorthand parsing. Halbarad v1 chooses explicit full Git sources to keep
  transport/auth/lock identity unambiguous; any later sugar must be an explicit
  client-side rewrite over the full source, never resolution identity.
- **Updates must be boring and readable.** Parallel downloads, skip unchanged
  commits, leave the old commit active on failure, continue other packages, and
  print one clear result line with old/new commit and user-visible changes.
- **Explain failures precisely.** File collisions, bad refs, auth failures,
  rate limits, and network errors should name the source and reason, never a
  generic failure.
- **Ownership matters even without copying into config.** Halbarad loads from a
  store rather than overlaying user config, but package IDs, script globals,
  completions, and future capabilities can still collide; track ownership and
  report conflicts clearly.
- **Keep lifecycle hooks lightweight.** Fish managers expose
  install/update/uninstall events; Halbarad should align any package lifecycle
  callbacks with existing script lifecycle/teardown design (B-068) rather than
  inventing a parallel mechanism.
- **Archive downloads are a later optimization, not the base transport.** They
  are fast for public host repos, but Git transport is needed for arbitrary
  URIs, private repos, SSH/credential helpers, exact commits, and submodules
  policy. A verified host-archive fast path can come later if benchmarks
  justify it.

### Git security and transport lessons

Git explicitly treats repository contents as untrusted and documents a security
boundary around clone/inspection:

- A transport clone sanitizes repository-local config and hooks; copying or
  extracting an untrusted `.git` directory does not.
- Local-path clones bypass the transport layer; a sanitized clone of a local
  untrusted repo requires `git clone --no-local`.
- Repository contents remain untrusted after cloning. Symlinks, path traversal,
  hooks, filters, helpers, and recursive submodule operations need explicit
  handling.
- Repository-controlled arguments do not inherit user intent; dangerous
  mechanisms must be restricted in protected configuration.
- Sparse checkout only controls the working tree, not what the clone downloaded;
  blobless/shallow filters reduce transfer, not trust.
  <https://git-scm.com/docs/gitsecurityboundary>
  <https://git-scm.com/docs/git-clone>
  <https://git-scm.com/docs/git-fetch-options>

### Cross-cutting takeaways and pitfalls

Takeaways shared by mature package managers and Fish plugin managers:

- Git is transport and content identity, not the package model: manifest intent,
  lockfile resolution, immutable store, update detection, trust, and loading are
  separate concerns.
- Locking exact commits is standard across Nix, Cargo, uv, lazy.nvim, sheldon,
  straight.el, and pesde. Branch/tag selectors are mutable; lockfiles are truth.
- Low friction matters: a tiny human-editable package list, one-line add/remove
  operations, explicit update, and concise per-package results.
- Check and apply must be separate. Check is read-only, cheap, async, and
  offline-tolerant. Apply is explicit and reviewable; storage commits are atomic,
  while failed multi-script loads leave earlier unit changes in place.
- Updates should skip unchanged commits, continue other packages, and report
  failures per package with the underlying error; committed storage is not
  automatically rolled back on script-load failure.
- Ownership and collisions still matter even without copying files into user
  config: package IDs, namespaces, script globals, completions, and capabilities
  can collide. Track ownership; display aliases are not identity.
- Direct Git sources avoid dependence on an unmaintained or centralized index;
  fish managers demonstrate both the simplicity and the missing guarantees.
- Security is separate from Git integrity: Git verifies repository bytes, not
  whether package code is safe to execute.

Pitfalls and footguns the design must avoid:

- **Mutable refs and ambiguity:** the default branch moves and can be
  force-pushed; resolve it once at add/update, store the full commit, and display
  the resolved commit.
- **Unavailable commits:** a force-pushed branch can make a previously locked
  commit unreachable on the remote. Keep active commits in the local object
  store/content store so locked state works offline and survives remote
  rewrites; fresh machines still need the source to be reachable.
- **TOCTOU between check and update:** a remote ref can move after a notice.
  Treat notices as snapshots; re-resolve on explicit update and report the
  actual commit transition.
- **Source/identity confusion:** full HTTPS URLs can move or be mirrored. Use
  explicit alias plus full source + commit in the v1 lock; duplicate aliases
  from different sources are conflicts, not silent substitution. Multi-package
  monorepos/subdirs are deferred.
- **No-central-repo tradeoffs:** there is no discovery or availability
  guarantee. Shared docs/URLs are manual; deleted/private repos require source
  access on a fresh machine. Removing a package must not risk deleting store
  content that another profile, active load, or restore path still needs.
- **Local path sources:** convenient for private clones and development but not
  portable or reproducible across machines; dirty worktrees have no commit
  identity. Treat them as explicit local packages loaded directly from the
  working tree, never as implicit network behavior, recorded only as local
  registry entries without a locked commit, and never silently substituted for
  a published package (or vice versa). Handle missing paths and symlink changes
  explicitly.
- **Local reload footguns:** auto-reloading on every file save can execute partial
  writes or broken code; capability expansion in an edited local manifest must
  re-approve. Start with explicit reload; make file watching opt-in with
  debounce/atomic-write handling and stop on the first failed unit while leaving
  earlier changes in place.
- **Pit-of-success regressions:** exposing raw Git errors, branch/tag/commit
  choices, detached HEADs, lockfile editing, conflicts, or cleanup chores in the
  normal UI turns a package install into Git maintenance. Hide mechanics by
  default, avoid corrupt state, and map failures to plain-language actions.
- **Lockfile drift/contamination:** ignoring a lockfile causes fresh machines
  to re-resolve default branches; hand-editing or non-atomic writes corrupt state;
  storing credentials, absolute store paths, or OS-specific paths makes it
  non-portable; merge conflicts must be recovered by re-resolving through the
  normal tool, not by guessing. Keep stable-sorted.
- **Dependency graph traps:** mutable branch dependencies, cycles, duplicate
  versions, eager recursive fetching, and executing plugin code during
  resolution (fundle's init-time dependency discovery) are fragile. Prefer
  declarative metadata and code-free resolution; design overrides/follows only
  if needed.
- **Git execution hazards:** shell-interpolated URLs/refs and option injection;
  repository-controlled metadata and submodules; untrusted `.git` metadata;
  symlink/path escapes and path traversal in manifests; interactive prompts or
  hangs. Use argument-vector Git calls, non-interactive process bounds, input
  validation, a local Git checkout from the mirrored objects, explicit
  `--no-recurse-submodules`, and manifest/entry path validation. Let installed
  Git own checkout behavior and configuration; do not copy `.git` into the
  package store or reimplement blob materialization.
- **Credential leaks / private repos:** tokens in URLs, lockfiles, logs,
  diagnostics, or updates. Halbarad never stores credentials or provides
  credential prompts/UI; it delegates HTTPS auth to the configured Git. Auth
  failures explain using `add-local` with a locally cloned checkout.
- **Archive fast paths:** host tarballs are fast but bypass Git protocols/
  credentials and can hide exact-commit verification. Any archive path must
  verify the exact commit/tree identity and remain optional.
- **Update UX failures:** mutating on startup, blocking render on network,
  aborting all packages on one failure, reinstalling unchanged commits, silent
  failures, unhelpful errors, rate-limit hammering, or auto-applying updates.
- **Lifecycle/loading hazards:** install/update/uninstall hooks execute code at
  sensitive times and can slow startup; package load order, shared globals, and
  teardown must be deterministic and aligned with existing script lifecycle.
- **Central registry rot:** OMF's unmaintained state and package-index failure
  modes are why the v1 client has no registry or index resolution path.

## Recommended model

### Source-only, no central registry

Support two explicit source modes:

- **Published Git sources:** complete HTTPS Git URL; resolved default branch
  commit stored immutably and recorded in the lockfile. Fetches run
  non-interactively through system Git, which owns transport, proxy/CA/TLS, URL
  rewrites, and credential helpers.
- **Local packages:** explicit machine-local checkout/directory, used for
  private repos cloned by the user and local development; loaded directly
  from the working tree and never locked into the immutable store or portable
  lockfile. Local overrides of published packages are deferred.

v1 requires the package manifest at the repository/checkout root;
subdirectory/monorepo packages are deferred.

Published package references identify:

1. Complete HTTPS Git repository URL.
2. Package alias/display label (not identity; identity is locked source +
   commit).

No central registry service or client-consumed index is part of v1. A
human-maintained docs/catalog list may recommend Git URLs, but Halbarad does
not resolve names through it. Any future index would need an explicit revisit;
it must not replace direct sources or change lock identity.

### Package names and aliases

The alias is the short name users type in package commands; it is separate
from source identity.

- **Identity:** normalized declared full Git URL + resolved commit SHA for
  published packages; canonical local checkout path for local packages. v1 has
  no subdir component.
- **Alias:** installation-global command token stored with the package
  registration in the global lockfile's git or local section. Alias is not part
  of source/commit identity, remains stable across updates, and is freed when
  the package is removed.
- **Manifest metadata:** v1 manifest has no `name` field. The alias comes from
  an explicit `as <alias>` or the source-derived default; manifest/script
  changes on update never rename an existing package.

Alias selection order:

1. Explicit user alias: `/packages add <source> as <alias>`.
2. Source-derived default:
   - Published HTTPS Git URL: last two path components (`owner/repo`), with
     one trailing `.git` stripped; single-segment repository paths use the final
     component.
   - Local checkout: checkout directory basename.
   - If the result is empty or invalid, fail and require `as <alias>`.
   - No subdirectory-basename branch in v1.

Examples:

```text
https://github.com/acme/mume-tools.git                 -> acme/mume-tools
https://gitlab.com/group/subgroup/mume-tools.git       -> subgroup/mume-tools
https://host/mume-tools.git                            -> mume-tools
~/code/private-tools                                   -> private-tools
```

Conflict and validation rules:

- Check against the installation-global package namespace (published and local
  entries).
- Any existing alias is a conflict, including the same source identity. Fail:
  `name conflicts; supply a distinct alias with as <alias>`.
- No fallback to the next candidate, no auto-suffix, and no overwrite.
- Aliases are exact and case-sensitive. Allow `/` for qualified names such as
  `acme/mume-tools` or explicit `Ax`. Reject whitespace/control characters,
  leading `-`, `.`, `..`, and empty segments.
- No fuzzy or short-name resolution: `load mume-tools` does not implicitly
  match `acme/mume-tools`.
- Host is not part of the default alias; cross-host collisions fail and require
  an explicit alias.
- Updating/reloading never renames an alias; remove frees it.

### Global installation lockfile

Package installation is installation-global under app home. The lockfile is the
authoritative registry of installed published packages and records their
complete resolved state:

- alias and source identity separate
- declared canonical/full HTTPS source URL (credential-free; not system Git's
  effective rewritten URL)
- resolved commit SHA (full SHA)
- dependency edges and resolved commits (deferred beyond v1; v1 packages are
  self-contained)
- trust/permission decisions that affect loading once capability-bearing APIs
  exist (future schema addition; not in v1)

The v1 format is:

```toml
[git."acme/mume-tools"]
source = "https://github.com/acme/mume-tools"
commit = "0123456789abcdef0123456789abcdef01234567"

[local."private-tools"]
path = "/Users/me/code/private-tools"
```

Missing `[git]`/`[local]` sections mean empty. The manifest in the store or
local checkout owns entrypoint and other package metadata. Mirror/store paths,
check results, load state, timestamps, and profile selection are derived or
 runtime state, not registry fields. Unknown fields are currently ignored;
 wrong types, invalid aliases, credentials in URLs, and unsafe paths still fail
 without silently rewriting the file.

Rules:

- Installation from a lockfile is deterministic and offline when the commit is
  already in the local store.
- `add` and explicit `update` are the only operations that resolve refs;
  `update` rewrites the lockfile atomically after fetching/validating.
- `check` reports newer commits without changing config, lockfile, store
  materialization, or loaded scripts.
- A remote default-branch move never changes the active checkout without an
  explicit update; the lockfile pins the commit even if the remote ref moves.
- Startup, restore, reconnect, and script loading never re-resolve refs or
  advance commits.
- The lockfile is generated and atomically rewritten by Halbarad, never
  hand-edited, human-readable, and stable-sorted. It contains
  no credentials or absolute store paths; local checkout paths appear only in
  local entries. Published entries remain portable across machines.
- `source` records the declared canonical input URL, never system Git's
  effective rewritten URL, proxy/credential settings, or other machine-local
  transport configuration.
- Local package registrations (including private-repo checkouts and development
  worktrees) live in the same lockfile's local section and never alter a
  published package's locked Git entry.
- Startup restores locked Git commits and registered local checkouts
  automatically; removing a package updates its lockfile entry. Removal requires
  a clean script VM and leaves immutable store entries intact rather than
  promising automatic garbage collection.

### Proposed reference syntax

V1 supports complete HTTPS Git URLs with no selector settings:

```text
https://github.com/acme/mume-tools.git
https://github.com/acme/mume-tools
```

Design rules for references:

- Complete HTTPS URL is required. Do not expand `owner/repo`,
  `github:owner/repo`, or registry names into implicit hosts/URLs.
- Normalize trailing `/` and `.git` for cache identity and display, and reject
  credential-bearing URLs rather than stripping credentials.
- Input syntax rejects SSH, `file://`, plain `http://`, `git://`, remote
  helpers, query/fragment selectors, and credential-bearing URLs in v1. User
  Git URL rewrites/transport policy are delegated to system Git; Halbarad always
  passes and records the declared canonical HTTPS source.
- Resolve the remote default branch once at `add`/`update` and lock the commit;
  never follow its moving head later. Explicit branch/tag/commit selectors,
  semver constraints, and abbreviated revisions are deferred.
- The root `halbarad-package.toml` must be at the source root; subdirectory
  selectors are not supported in v1.
- A direct local path/worktree is a **local package** (below): loaded in place,
  never locked, with dirty state clearly flagged and never treated as a
  reproducible install.
- Halbarad does not manage or store credentials or SSH agents. Fetches run
  non-interactively (no TTY, closed stdin, terminal prompts disabled), but
  configured Git credential helpers and URL rewrites are honored by the
  installed Git. If auth fails, show plain-language guidance to clone the
  repository locally using the user's own Git client and add that checkout via
  `add-local`. Never store repository secrets in config/store/lock/logs.
- Tests exercise local Git repositories through backend/test fixtures, not
  through published reference syntax.

### Local packages and development sources

Local packages are a first-class source mode, not a shortcut through the
published package pipeline. They cover both private repos cloned manually and
local development checkouts:

- A user can register a local checkout as a local package with `add-local`.
  Both a plain directory and a Git worktree are valid; the working tree is used
  directly, so uncommitted/untracked edits are visible on explicit reload.
  Halbarad does not fetch/pull/push local repos. Local overrides of published
  packages are deferred in v1; use `add-local` after removing the published
  entry if the alias conflicts.
- Local packages are machine-local entries in the global lockfile's local
  section. They are never copied into the immutable store, never
  committed/pushed automatically, never commit-locked, and never resolved on
  another machine.
- `/packages` and `/packages info` visibly mark `local`, show the local path,
  and never silently substitute a published package for the local checkout (or
  vice versa).
- A missing local path or invalid manifest fails visibly with a clear diagnosis.
- Explicit reload is the baseline workflow: validate the new manifest/code and
  apply the package script units sequentially in manifest order; a syntax/load
  failure stops processing, reports the error, and leaves earlier changes and
  unaffected old units in place. Once capability-bearing APIs exist, expansion
  requires re-approval.
- No file watching, automatic reload, or startup auto-loading in v1: local edits
  take effect on explicit `/packages reload <alias>`, and installed packages
  must be loaded explicitly after each startup. Existing `/packages` commands
  cover local UX; no extra local commands.
- Git update checks/updates skip local records; the user updates a private/local
  clone with their own Git tooling. v1 packages are self-contained; dependency
  declarations and resolution are deferred.
- Local mode does not bypass safety: entrypoints stay within the selected root,
  dangerous repository metadata is not executed, and default-deny capability
  rules will apply when capability-bearing APIs exist. Server/GMCP input can
  never register a local path. No permission prompt is needed in the current
  sandbox, but local packages remain untrusted input for path/manifest
  validation.

### Update checking without mutating state

Separate three operations:

- **Check:** manual `/packages check [alias]` only in v1. Cheap remote ref
  lookup (`git ls-remote` or equivalent), compare the remote default branch SHA
  with the locked SHA. No checkout, no lockfile write, no script reload, and no
  persistent check cache. Network failure leaves installed packages usable
  offline. Results are advisory snapshots; the remote may move before the user
  acts.
 - **Update:** explicit user action only. Fetch the chosen commit into the Git
   object cache, materialize it in the content store, validate
   manifest/entrypoints, update the lockfile atomically, then reload affected
   packages. Re-resolve at apply time and report the actual old → new commit.
   Skip unchanged commits, process independent packages sequentially, and
   continue past per-package failures. If the updated scripts fail to load, the
   new commit remains locked and the failure is reported; previously loaded
   scripts remain active until a later reload, reset, or removal. Report one
   concise line per package with old → new commit.
- **Restore/install:** materialize exactly what the lockfile says; never
  silently advance a branch.

An explicit check runs asynchronously off the shell critical path when invoked
and reports concise per-package results (old → new commit or up-to-date); it
never mutates state or auto-applies.

`/packages` is parsed in `halbarad-slash-commands` and dispatched by the
supervisor to the `ScriptedEngine` VM facade, which directly owns the
`PackageManager` and package load state.

B-120 moved all `/packages` operations onto the supervisor's singleton
`JobSlot`: validation/Git/network work, registry/manifest/store reads, package
script source reads, and storage commits (`add`, `add-local`, `remove`,
`update`) run through `PackagePreparationInput::prepare` on a dedicated worker
 thread with its own local Tokio runtime. The supervisor applies
 `PreparedPackageOperation` on the event loop through
 `ScriptedEngine::apply_package_preparation`, keeping Lua/script compilation,
 load from prepared sources, load-state reconciliation, in-place `RuntimeConfig`
 settings application, and outcome routing on-loop. Package preparation
 self-enforces a 60s overall deadline.

If on-loop script loading fails after an `add` or `update` storage commit,
`apply_package_preparation` reports the error and leaves the committed storage
entry in place; there is no automatic rollback job. Failed `add`/`add-local`
entries remain registered but unloaded; failures are reported immediately
rather than stored. Failed updates leave the new commit locked while previously
loaded scripts remain active until a later reload, reset, or removal. There is
no inline `execute_sync` package path.

While a job is active, application slash commands other than `/quit` are
refused immediately; there is no queue or `/cancel`. `/reset` is also refused
while busy, so no stale-result generation is needed. Dropping the
supervisor or quitting the process detaches the worker; Git children use
`kill_on_drop` and package preparation owns its timeout. General config/script
I/O offload remains tracked by `B-120`. There is no automatic startup/periodic
check, no auto-update/auto-forward policy, and no persistent check cache in v1.

### Storage and materialization

App-home layout; `<data>` is app home (`HalbaradDirectories::home_dir()`):

```text
 <data>/packages.toml                     # installation-global package registry (git + local)
 <data>/packages/.lock                    # advisory lock for package mutations (no persistent state)
 <data>/packages/git/<source-id>.git/     # bare mirror/object cache per repo
 <data>/packages/store/<commit>/          # immutable materialized package tree
 ```
The lockfile is installation-global machine-local state with separate Git and
local sections; local checkout paths appear only in local entries.

Keep this shared split: `git/` avoids refetching repository objects across
aliases and supports offline materialization, while commit-keyed `store/`
deduplicates immutable package trees and makes active references
commit-addressable. The cost is extra cache storage and reference-aware cleanup;
per-alias `<alias>/<commit>/` snapshots were not chosen because they duplicate
shared commits and couple cleanup/provenance to global aliases.

- Store keyed by commit so identical commits are deduplicated across aliases
  and future profiles. Keep active locked commits cached even if remote
  branches are force-pushed or repos disappear.
 - Materialize into a temporary directory, validate the manifest and scripts,
   then atomically move into the store; store entries are immutable.
- Store entries are write-once and never repaired automatically. If an existing
  store entry is missing required files or fails validation, fail with the
  validation error and store path instead of deleting, repairing, or
  rematerializing it. Leftover temporary directories are ignored, not cleaned.
- Package mutations (`add`, `add-local`, `update`, `remove`) acquire one
  installation-wide OS advisory lock with try-lock semantics and fail
  immediately when another Halbarad process holds it. No wait loops, retries,
  stale-lock cleanup, or merge logic. Lock release is automatic on process
  death; startup, resolve, and check paths take no lock. While holding the
  lock, a mutation loads `packages.toml` and fails if it differs from the
  process snapshot, rather than overwriting another writer's changes.
- Shared bare-mirror mutations happen only under the package mutation lock. A
  missing mirror is initialized once; an existing path that is not a complete
  bare mirror (missing `HEAD`) fails with the mirror path instead of being
  reinitialized automatically.
- Materialize by local Git checkout from the shared bare mirror into the
  temporary directory (`git clone --local --no-checkout` followed by
  `git checkout --detach <commit>`), following normal Git checkout semantics
  and the Cargo/uv precedent. Remove checkout `.git` metadata before exposing
  the store entry. Pass explicit contract flags such as
  `--no-recurse-submodules` where Git could otherwise recurse; do not inject
  blanket safety overrides or reimplement Git object materialization.
- The global lockfile is authoritative for the current installation. The
  immutable store is a cache: removal and lock updates do not eagerly delete
  store entries. Do not promise automatic reference-counted garbage collection.
  An explicit cleanup command may be added later as a best-effort convenience,
  never as part of remove/update success or correctness.
- Users manage installed packages through `/packages`; the generated lockfile
  is maintained automatically and users should not hand-edit a resolved commit
  graph. Keep local install/ownership records separate from dotfiles, like
  Fisher's `fisher_records`.
- Published packages never load from a mutable Git worktree. Only explicitly
  registered local packages load directly from their worktree; they are
  revalidated and reloaded explicitly (or via opt-in watch later).
- All Git operations are logged, async, bounded, and cancellable; startup must
  render the shell immediately from the installation-global locked state.

### Package manifest and loading

Each package repository carries a root `halbarad-package.toml` manifest.
There is one current manifest format:

```toml
scripts = ["main.luau", "ui.luau"]
```

`scripts` is an ordered, non-empty list. Every script path must be relative,
stay inside the package root after canonicalization, and resolve to a regular
file; duplicate script entries (including duplicates after canonicalization)
are rejected. Scripts load as independent script units in manifest order; this
is not a module/`require` system, so additional `.luau` files are still not
auto-loaded or importable until module loading exists.

User-config direction (`plan/user-config.md`) extends package TOML beyond
`scripts` to support top-level runtime shell settings using the same runtime
`RuntimeConfig` parsing/validation rules as user config; package scripts
declare GMCP modules through `gmcp.register`/`gmcp.unregister`; user-only
`lines_transcript_memory` and `lines_resize_replay` limits are not package
settings;
packages declare no `endpoint`. When packages are loaded, their specified nodes
merge into user config/defaults in load order (last writer wins); unspecified
nodes and unspecified fields/entries retain their previous values. Replacement
policy is per node: `banner` and `compound_delimiter` replace the whole value;
`[dock]`, `[shell_bindings]`, and `[keymap]` merge specified fields/entries
(package keymap entries prepend without discarding user bindings).
Package runtime settings parse into typed `RuntimeOverrides` with `Option`
fields before `RuntimeConfig::merge`, so invalid settings are rejected at
manifest parse. Reload reapplies the package's settings as newest writer,
`/reset` leaves settings unchanged, and packages are loaded manually (no
automatic package loading).

Manifests have no `name`, `version`, or permissions fields yet. Future
capability declarations will be a schema addition once external capabilities
exist. Semantic/labeled packaging versions are out of scope; identity is
source + locked commit (or canonical local path).

Aliases are unique within the installation-global package namespace; two
sources claiming the same alias are a conflict requiring an explicit alias,
never source substitution. Identity is source + commit (or canonical local
path); changing/migrating a package's source under the same alias requires an
explicit operation rather than silent mirror swapping.

Halbarad scripts currently have one shared VM and no module/import system.
Packages are self-contained and may declare multiple root scripts loaded in
order; each script remains an independent unit sharing the VM. Transitive
dependencies, per-package isolation, and namespaced module semantics are
deferred; module loading is the first fast-follow candidate beyond manifest
script lists and does not change the lock/store contract.

### Packages, scripts, and VM lifecycle

A package is a distribution/trust/lifecycle wrapper around an ordered list of
root scripts from its `scripts = [...]` array. Every script path is
relative to the package root, validated to have no absolute path, no `..`, no
symlink escape, and must resolve to a regular file. Additional `.luau` files
are not auto-loaded and cannot be imported until the module system exists.

Script sources:

- `config.scripts`: user-owned scripts loaded in configured order.
- Package scripts: owned by package registrations; one ordered script unit per
  manifest `scripts` entry.
- `/scripts load <path>`: session-only ad-hoc scripts.
- Package scripts use the existing scripting API unchanged; package alias is
  the owner label in notices/errors, and package alias itself does not create a
  command (scripts register aliases/triggers as usual).

Loading and ownership:

- Load order is deterministic: user-config startup scripts load at startup in
  configured order before connecting. Installed packages are not auto-loaded;
  explicit package load/reload applies units in manifest order and package
  runtime shell settings after user config/defaults in load order (last writer
  wins). Package scripts declare GMCP modules through `gmcp.register`; dynamic
  loads resync effective GMCP supports without reconnecting.
- Every script has one default display identity, used in conflict warnings,
  `/scripts`, lifecycle notices, and package failure details: a raw/config/ad-hoc
  script is `<path>`; a package-owned script is `<alias> (<path>)`. A package's
  script unit is paired across reload/update by its manifest-relative path, so
  update/reload may change the resolved canonical source path while preserving
  unit identity and alias; replaced units re-register at the end of temporal
  registration order.
- Each unit has generation-owned registrations (triggers, aliases, timers,
  GMCP/connection callbacks). Reload loads the new source and swaps registrations
  atomically; failure preserves previous registrations. Multi-script package
  load/reload/update applies units sequentially in manifest order; a failure
  stops remaining changes, leaving earlier changes applied and later/unchanged
  old units active. Unload removes registrations; package removal uses clean-VM
  removal instead.
- Shared VM means globals/tables are not isolated between config scripts and
  packages; reload/unload cannot erase globals, and failed loads can leave
  globals defined before the error. Packages should be self-contained; aliases
  resolve in registration order, with reloaded/replaced units moving to the end.
  Per-package environments/VMs are deferred.
- Capability ownership attaches to the package script generation so host API
  calls from package callbacks can check that package's approved capabilities.
  Config scripts remain user-local trusted scripts.
- Package runtime state is separate from registry membership: `ScriptHost`
  records own loaded script paths plus package alias/name metadata. Installed
  packages remain listed in `/packages` after a load failure and show
  `(loaded)` only while their scripts are active; `/packages info` shows
  loaded/not loaded, and failures are reported by the failing command rather
  than persisted. `/reset` clears loaded script state without touching the
  registry.
- Package load and reload check every manifest script path before loading a
  package. If any path is already loaded, emit a warning with its script
  identity and skip the entire package without adopting ownership.
  `/packages load` keeps an explicit conflict error. Retry with `/packages load`
  after `/reset`; no failure state is stored.

Commands and VM lifecycle:

- `/scripts` is list/load/reload only; no `/scripts rebuild` or `/scripts reset`.
  Package-managed scripts display their `<alias> (<path>)` identity and every
  package script path redirects raw load/reload to `/packages`; raw reload of a
  package script redirects to `/packages reload <alias>`.
- `/packages` owns package lifecycle including `load` and `reload`. Package
  reload/update swaps only that package's script units, re-registering them at
  the end of temporal registration order in manifest order; other script units
  are untouched. `/packages remove` succeeds only when the VM is clean (no
  loaded script units); otherwise it tells the user to run `/reset` first.
- `/reset` is top-level: replace the VM with an empty one without disconnecting,
  clearing all scripts/globals/callbacks/timers/GMCP desires and script-owned
  session state, while leaving package registry entries intact.
- After `/reset`, the VM is empty. Restart Halbarad to reload user-config
  startup scripts, or use `/packages load <alias>` to attach one installed
  package.

### Trust and capabilities

The current Luau environment allows no interaction outside Halbarad (no OS,
filesystem, network, process, clipboard, or secrets surfaces), so package
installation/loading does not ask for permission approval yet. Explicit
`/packages add` and `/packages add-local` remain user actions; package manifests
and materialized trees are still untrusted input for parsing, path, and
repository-safety checks.

When capability-bearing APIs are introduced, B-119 tracks the package trust and
privilege model; the capability model is: `fs.read`, `fs.write`, `net`, `process`, `clipboard`,
`secrets`, `gmcp.send`, default-deny outside the package/profile directory, and
package trust/signatures. Minimum package-manager rules at that point:

- Installing/first-loading a package that requests capabilities presents its
  source, resolved commit, entrypoint, and requested capabilities, and requires
  explicit approval.
- Local packages are explicit user opt-in, visibly marked `local`, and subject
  to the same default-deny capabilities. Capability expansion on reload requires
  re-approval; local mode never bypasses path containment or trust boundaries.
- No automatic package installation from server output or GMCP. Server
  suggestions may be displayed later, but user action is required.
- Delegate working-tree materialization to installed Git with normal checkout
  semantics, and do not recursively initialize submodules. Input sources are
  validated as credential-free HTTPS URLs, so untrusted content cannot
  introduce `ext::`/remote-helper protocols. The user's installed Git
  config/hooks are user policy, not repository input. Manifest and entrypoint
  paths are containment-checked so packages cannot escape their materialized
  tree.
- Never copy a `.git` directory into the store.
- Lockfile records resolved full source so transitive dependencies cannot be
  silently substituted by a same-named package from another source. Package
  display aliases are not identity.
- Signature verification is deferred in v1 (the current sandbox has no external
  capabilities). Once greater permissions/capability-bearing APIs are
  introduced, require package signing in addition to explicit capability
  approval. Delegate cryptographic verification to installed Git's configured
  `verify-commit`/`verify-tag` and user GPG/SSH configuration rather than a
  custom Halbarad keyring or signature format.

### Pit of success for non-Git users

Normal package interactions assume no Git knowledge:

- Adding a copied HTTPS Git URL just works: Halbarad accepts common HTTPS URL
  forms (including trailing slash/`.git`), normalizes as needed, resolves the
  default branch once, locks the commit, validates, and loads. Users never
  choose a branch, tag, commit, or checkout directory.
- Package UI speaks in outcomes, not Git internals: `installed`, `up to date`,
  `update available`, `update failed`, `local`.
  Technical source/commit details are available in `info`, not required to act.
- Update check never mutates state; update is explicit, one-step, and validates
  failures. There are no merge/rebase conflicts, detached HEADs, pull failures,
  submodule traps, or manual lockfile repair because Halbarad always materializes
  isolated immutable revisions and never treats user worktrees as install
  targets.
- Failures report the error and suggest the next action in plain language
  (network offline, auth not satisfied by configured Git → clone locally and add
  as a local package, source moved/deleted, invalid package manifest), with raw
  Git output available in details/diagnostics rather than
  as the only message.
- Missing or too-old Git is detected early with actionable guidance, and auth
  failures name the local-clone path. System Git remains the backend; an
  embedded implementation would be a deliberate future revisit, not a v1
  assumption. No central service or account is required.
- Removing a package, switching commits, using offline state, and restoring
  exact locked state require no manual filesystem or lockfile work.
- Local packages are equally explicit: add a path (for example a private repo
  cloned locally), see a clear `local` badge, reload explicitly, and remove on a
  clean VM. Local overrides of published packages are deferred.

### Git backend

V1 shells out to the system `git` binary through a narrow `GitBackend`
abstraction. Resolve `git`/`git.exe` from PATH and report command failures
directly, including an actionable diagnostic when the executable is missing.
No embedded `gix`/`git2` backend or fallback in v1.

Implementation lives in `crates/halbarad-package` as its `git` submodule;
extract a separate Git crate only if another consumer or independent transport
policy emerges later.

Delegation principle: Halbarad uses the user's system `git` executable and
defers as much as possible to that instance's configuration, policy, and
behavior. Wherever possible, avoid custom Git behavior and do the simplest
thing by delegating to the installed, configured Git. Git owns transport,
TLS/proxy/CA, redirects, URL rewrites, credential helpers, hooks, and normal
config. Halbarad owns only package boundaries and safe process execution.

Rules:

- Accept credential-free HTTPS source URLs only; validate syntax before
  spawning Git (reject embedded credentials, query/fragment selectors, remote
  helpers, and non-HTTPS schemes). Do not inject protocol-allowlist or
  URL-rewrite overrides; installed Git config/policy is authoritative for
  transport.
- Invoke with strict argv arrays via native OS process APIs, no shell
  interpolation; async, bounded timeouts, kill-on-cancel/drop.
- Capture bounded stdout/stderr. Any non-zero exit fails the operation; keep raw
  stderr for diagnostics and don't build brittle platform-specific exit-code
  taxonomies.
- Run non-interactively: no TTY, closed stdin, `GIT_TERMINAL_PROMPT=0`.
  Configured credential helpers may supply credentials; Halbarad never stores
  credentials or provides credential prompts/UI. Auth failure gives the
  clone-locally + `add-local` guidance.
- Do not add blanket per-invocation safety overrides for hooks, filters,
  autocrlf, LFS, or protocol policy. Defer checkout content, modes, symlinks,
  and attributes to normal Git semantics; pass only contract flags needed (for
  example `--no-recurse-submodules` where Git could otherwise recurse).
- Use normal Git commands for Git behavior (`ls-remote --symref`, fetch,
  `clone`, `checkout`); parse only the minimum output needed. Do not duplicate
  Git ref/protocol logic or blob materialization.
- Package mutations acquire the single installation-wide advisory lock with
  try-lock and fail immediately when busy; no retry or stale-lock cleanup.
  Read-only startup/resolve/check paths do not lock. Shared bare-mirror
  mutations occur only under this lock, and a mutation verifies the on-disk
  `packages.toml` still matches its process snapshot before writing.
- Never automatically repair unexpected package state: invalid existing store
  entries are not deleted or rematerialized, incomplete mirrors are not
  reinitialized, and leftover temp directories are ignored. Fail with the
  exact path and user action.
- Materialize through a local checkout into a temp directory under the same
  parent, validate the manifest and scripts, remove `.git`, then rename into
  the commit store. Delegate checkout details to installed Git.
- Keep manifest and script path validation: reject absolute paths, `..`,
  and script symlink escapes from the package root. On Windows use OS-native
  `OsStr` paths and the same generic failure path; add focused path/rename tests
  when CI supports Windows.
- Tests use a backend seam/test-only local fixture path, not published reference
  syntax; fixture Git setup isolates config so developer settings cannot affect
  repository construction.

## Command surface

### `/packages`

```text
/packages
/packages info <alias>
/packages add <https-git-url> [as <alias>]
/packages add-local <path> [as <alias>]
/packages remove <alias>
/packages check [alias]
/packages update [alias|--all]
/packages load <alias>
/packages reload <alias>
```

| Command | Effect |
|---|---|
| `/packages` | List installed packages, aliases, sources, local status, and load state |
| `/packages info <alias>` | Show source, commit, manifest scripts, local path, loaded state, and declared capabilities when supported |
| `/packages add <https-git-url> [as <alias>]` | Fetch/validate/lock, register, and load all manifest scripts |
| `/packages add-local <path> [as <alias>]` | Register a local checkout and load all manifest scripts; never fetched or locked |
| `/packages remove <alias>` | Remove the package's registry entry and detach package identity from any loaded scripts; scripts remain loaded until `/reset` |
| `/packages check [alias]` | Read-only remote update check; never mutates state or reloads |
| `/packages update [alias\|--all]` | Re-resolve/fetch/validate/update; reload a loaded package's script set sequentially and stop on first failure |
| `/packages load <alias>` | Attach an installed, not-currently-loaded package's scripts to the VM; refuses if any manifest script is already loaded outside the package (use `/reset`) |
| `/packages reload <alias>` | Revalidate and apply that package's script set sequentially; failure stops remaining changes and leaves earlier changes in place |

Package scripts = one ordered set of script units. Updates/reloads re-register
the package's script units at the end of temporal registration order in
manifest order and do not rebuild other scripts; newly added manifest scripts
also register in manifest order. Removed in v1: `/packages restore`,
`/packages dev`, and `/packages dev off` (local checkouts use `add-local`).

### `/scripts`

```text
/scripts
/scripts load <path>
/scripts reload <path>
```

| Command | Effect |
|---|---|
| `/scripts` | List loaded script units using `ScriptIdentity` (`<path>` or `<alias> (<path>)`) |
| `/scripts load <path>` | Load a raw config/ad-hoc `.luau` file as a new unit |
| `/scripts reload <path>` | Atomically replace that loaded raw script unit; failure preserves previous registrations |

Package-managed entries are reloaded only via `/packages reload <alias>`; raw
reload of a package entry redirects there. Removed: `/scripts reset` and
`/scripts rebuild`.

### `/reset`

```text
/reset
```

Replaces the script VM with an empty one without disconnecting. Clears all
scripts, Lua globals/tables, triggers, aliases, timers, GMCP/connection callbacks,
and script-owned session state. Package registry entries remain.
Restart Halbarad to reload user-config startup scripts, or use `/packages load
<alias>` to attach one installed package. `/packages remove` is permitted only
while the VM is clean.

### Existing commands unchanged

```text
/connect [endpoint|preset]
/disconnect
/quit
/globals list|show <name>|export <name> <path>|clear <name>
/prompt-echo inline|separate|off
/password
```

Naming is decided: the user-facing term is “package” and `/packages` is the
command surface.

Potential delight features after the core works:

- Startup background update notice with one-command preview/apply.
- Fisher-style human output: one line per package (`installed`, `updated`,
  `removed`, `unchanged`, `failed`) with commit and user-visible changes;
  failures last with exact source/reason.
- Update preview with old/new commit summary and changed-file summary.
- Lockfile diff view for reproducing a working setup on another machine.
- Opt-in file watching for local packages with debounce, explicit reload
  behavior, and clear dirty-worktree status.
- Shared documentation/example package lists with copyable full Git URLs;
  Halbarad itself never resolves them as a registry.

## Proposed phases

1. **Spike and contract:** finalize full-URL reference grammar, manifest/lock
   schemas, store layout, and Git backend boundary; build isolated local-Git
   contract fixtures.
2. **Deterministic install/load:** direct HTTPS Git references, bare object
   cache, immutable store materialization, global lockfile write/read,
   list/add/remove/load/reload, explicit local package registration loaded
   from worktree without touching lock (private-repo clones and local
   development), ordered multi-script package units,
   `/scripts` list/load/reload, top-level `/reset`, clean-VM removal; no
   permission prompt until capability-bearing APIs are introduced.
3. **Manual checks, explicit updates, reproducibility:** manual `/packages check`
   (`ls-remote`), explicit update, offline restore, lockfile diffs and exact
   lockfile tests.
4. **Capabilities and security hardening:** introduce capability-bearing APIs
   and permission declarations/runtime enforcement from B-119, input
   validation and Git checkout materialization tests, manifest/entry path
   containment tests, and optional signed-package policy delegated to Git's
   configured `verify-commit`/`verify-tag`.
5. **Ecosystem polish:** auth-failure/local-package UX, package scaffolding/lint,
   diagnostics/doctor, plain-language error mapping and pit-of-success workflow
   review, docs and shareable example URL lists. Convenience shorthand or an
   index/catalog would require an explicit revisit; neither is in the v1
   resolution path.

## Fast follow (beyond v1)

First candidates after the v1 core lands:

- **Multi-script packages (implemented):** ordered manifest
  script list, package ownership of multiple script units, one shared script
  identity, explicit runtime loaded state, deterministic load order, sequential
  script-set load/reload/update that stops on first failure, and B-114 startup
  conflict policy.
  Module/`require`-style sibling resolution remains deferred.

Deferred beyond v1: transitive dependencies and dependency graph, per-package
VM/isolation, lifecycle hooks, automatic update checks/notices and persistent
check cache, local overrides, explicit restore commands, and
subdirectory/monorepo packages.

No central registry service or client-resolved index is in scope. Full Git
sources plus a local lockfile and a safe store are enough for a compelling
release; discovery stays outside the client as shared documentation/URLs.

## Deferred test coverage follow-ups

Recorded from the package implementation audit (PKG-T01–PKG-T06); see backlog
B-122. PKG-T05 supervisor/PTY/config lifecycle coverage landed on 2026-12-28;
the remaining gaps are:

- **PKG-T01 — Git backend failure paths:** missing Git executable, too-old
  version, non-zero exits, timeouts/kill behavior, malformed or empty
  `ls-remote` output, fetch/clone/checkout failure, and fixture Git-config
  isolation.
- **PKG-T02 — Store lifecycle:** valid existing store reuse, unchanged update,
  temporary-directory cleanup on materialization failures, and edge cases
  around the remove/reinstall recovery flow. Basic missing/corrupt store
  guidance and reinstall cache replacement are covered.
- **PKG-T03 — Path and manifest edge cases:** manifest script symlink escape
  from a local package root, script pointing at a directory, checkout paths on
  Windows, case-colliding checkout paths on case-insensitive filesystems, and
  symlink/executable-bit checkout behavior on Unix.
- **PKG-T04 — Registry validation and save failures:** non-canonical source,
  relative local paths, abbreviated or uppercase commits, missing required
  fields, invalid aliases, save failure and temporary-file cleanup; overwrite
  replacement is covered. Verify Windows replacement behavior in Windows CI.
- **PKG-T05 — Supervisor/PTY/config lifecycle (remaining):** mixed
  `/packages update --all` outcomes and mixed `/packages check` local/Git/errors.
  Covered: event-loop and PTY `/packages add-local`/listing, busy rejection,
  explicit package loading, package runtime shell settings application,
  duplicate config/package entry paths, `/reset` clearing package ownership
  before `/packages load`, and package-path protection/identity across
  `/scripts load`/listing. There is no supervisor cancellation protocol
  (`plan/supervisor-async-job.md`); `/quit` drops pending jobs.
- **PKG-T06 — Direct script replacement tests:** temporal registration order
  after replacing an earlier script with later scripts present, rejecting
  replacement onto an already-loaded path, and preserving old registrations on
  failure. The deleted-old-script-path case is covered.

## Open questions

None for v1; remaining items are implementation details or deferred features.

## Sources

- Nix flakes and lockfiles: <https://nix.dev/concepts/flakes.html>
- Cargo Git dependencies: <https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html>
- Cargo lockfiles: <https://doc.rust-lang.org/cargo/guide/cargo-toml-vs-cargo-lock.html>
- uv locked Git dependencies: <https://docs.astral.sh/uv/concepts/projects/sync>
- lazy.nvim lockfile: <https://lazy.folke.io/usage/lockfile>
- lazy.nvim usage: <https://lazy.folke.io/usage>
- sheldon: <https://github.com/rossmacarthur/sheldon>
- Fisher: <https://github.com/jorgebucaran/fisher>
- Fisher 5.0.0 release notes: <https://github.com/jorgebucaran/fisher/releases/tag/5.0.0>
- Oh My Fish: <https://github.com/oh-my-fish/oh-my-fish>
- Oh My Fish package docs: <https://github.com/oh-my-fish/oh-my-fish/blob/master/docs/en-US/Packages.md>
- fundle: <https://github.com/danhper/fundle>
- Homebrew taps: <https://docs.brew.sh/Taps>
- pesde dependencies: <https://docs.pesde.dev/guides/dependencies>
- pesde self-hosting indices: <https://docs.pesde.dev/guides/self-hosting-registries>
- mise plugins: <https://mise.jdx.dev/plugin-usage.html>
- straight.el: <https://github.com/radian-software/straight.el>
- Git security boundary: <https://git-scm.com/docs/gitsecurityboundary>
- Git clone/fetch/sparse: <https://git-scm.com/docs/git-clone>,
  <https://git-scm.com/docs/git-fetch-options>
