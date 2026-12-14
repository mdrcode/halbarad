# Merge Readiness: feat/scripting-v1

**Status:** archived; all items complete as of 2026-12-13

Stable IDs from the branch review. Do not renumber.

| ID | Severity | Status | Issue |
|---|---|---|---|
| MR-01 | P1 | done | Preserve `gmcp.register` / `gmcp.unregister` across `GmcpReady`; reserved module names are rejected. `crates/halbarad-script/src/host.rs`. |
| MR-02 | P1 | done | GMCP registration is ready-gated: call `gmcp.register` inside `gmcp.on_ready`; pre-ready calls error; `on_ready` runs immediately when already ready. No replay queue. |
| MR-03 | P1 | done | Same-endpoint reconnect keeps the engine and scripts; a different endpoint gets a new empty VM. `/connect` never loads scripts; `/config` owns script loading. See [session lifecycle](../session-lifecycle.md). |
| MR-04 | P1 | done | Engine tick clock is monotonic across shell recreation; script timers and GMCP keepalive survive `/config` and `/connect`. |
| MR-05 | P2 | done | Config-script load-time `send()` is ignored with a visible notice; `/load` runtime `send` still forwards. `src/app/scripts.rs`. |
| MR-06 | P2 | done | Preserve the visible screen across `/config` and `/connect` shell recreation. `PinnedRenderer::new_preserving_screen`; existing visible rows are treated as history. |
| MR-07 | P2 | done | Reject multi-cell/wide `fill` values in config and fall back to a space in the renderer for programmatic rows. |
| MR-08 | P3 | done | Reject malformed `[shell]`, `[shell.bindings]`, and `[shell.keys]` types instead of silently falling back to defaults. |
| MR-09 | P3 | done | Clippy is clean with `-D warnings`; plan trailing whitespace removed. |
| MR-10 | P1 | done | Fresh native terminal smoke pass after the dock/config rewrite: Kitty, iTerm2, Terminal.app, tmux, and ConPTY where available. 2026-12-13 pass; ConPTY unavailable (no Windows host). See [compatibility matrix](../../runbook/compatibility-matrix.md). |

All items completed as of 2026-12-13.
