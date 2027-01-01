# Shell Responsibilities

**Status:** current boundary reference; revisit tracked by B-109
**Last updated:** 2026-12-31

The shell is the **interactive presentation adapter** between the supervisor/application state and the terminal. Its jobs fall into these groups:

### 1. Terminal lifecycle and rendering
- Own the `TerminalShell` lifecycle through `halbarad-tui`'s terminal session/backend (`TerminalSession` / `CrosstermSession`) and `CrosstermSurface` output sink: enter/leave raw mode, bracketed paste, focus tracking, and crossterm input stream.
- Own `Renderer`: main-screen history, live dock, cursor placement, synchronized output frames, title/OSC writes. Renderer is a crossterm-free drawing sink.
- Handle terminal resize: mark resize pending; next render clears/rewraps/replays retained transcript lines + dock.
- Render the dock: composer, status/`${app_status}`, help pane, busy indicator, shell-variable templates.
- Render live partial state: incomplete script output, active composer, help overlay.
- Handle render/write errors and report them upward.

### 2. Input and composer state
- Own composer model: editing, cursor, selection, undo/redo, multiline insertion, paste, clear/reset.
- Keymap/action dispatch for editing, history navigation/search, completion tabbing, help scrolling, quit/interrupt.
- Completion integration: filter script hints, maintain completion preview, shell completion vocabulary.
- Prompt-aware submission: expand transcript leader, decide echo policy, split submitted command fragments, return `ShellInput` (`Line`, `Secret`, `Bytes`, `Empty`, `Interrupted`, `Internal`).
- Character-mode input and raw byte forwarding.
- Masked secret input: masked rendering, masked composer, secret state transitions, no secret echo/history/transcript.

### 3. Prompt and session interaction state
- Track live server prompt and generation (`PromptTracker`).
- Apply prompt echo policy (`Inline`, `Separate`, `Off`).
- Suppress duplicate server output for an already-committed prompt generation.
- Track readiness/busy state and session transitions.
- Handle `Secret(bool)`, `CharacterMode(bool)`, prompt clear/restore, and submit-time prompt stashing.

### 4. Transcript commit scheduling
- Turn presentation intents into final logical transcript lines:
  - server lines and `EngineOutput` → `ServerOutput`
  - standalone prompt echoes → `ServerPromptEcho`
  - local input echo → `UserInput`
  - complete script-output lines → `ScriptOutput`
  - notices → `ClientNotice { level }`
  - expanded startup/reset banner → `ClientBanner`
- Shape and buffer where presentation semantics require it:
  - `OutputLineBuffer` for chunked script output
  - multi-line text splitting
  - inline prompt + input composition
- Commit into the supervisor-owned `Transcript` through `Transcript` binding/ID assignment, in display order.
- Keep commits terminal-side-effect-free; `Shell::render` owns composing and drawing the live frame.
- Truncate individual logical lines above the transcript line byte cap with a fast byte-length check and token/grapheme-aware slow path.
- Preserve transcript across `/connect`, `/disconnect`, and `/reset`; flush pending output where appropriate.

### 5. Presentation actions and notices
- Apply `ShellAction`s: server prompts/lines, readiness, secret, character mode, script output, engine output, notices, notifications, completion hints, and ambient context annotation updates.
- Own notice ANSI styling and severity preservation; commit notices directly in action order.
- Own shell-local `app_status` wording for connection, prompt-echo, and secret-input state; protocol/session telemetry is logged instead of routed through shell status events.
- Apply notices, including persistence warnings routed by the supervisor.

### 6. Configuration and session lifecycle
- Apply shell config (`apply_config`): banner, prompt, leaders, dock layout, title bindings, completion/notification settings, help text.
- Expand templates using endpoint, status, mode, prompt, and shell variables.
- Manage shell-side session reset: flush pending output, reset prompt/input/completion state, and emit the banner; the next render replaces the live dock.
- Startup `open` and shutdown `finish` behavior.

### 7. Input history presentation
- Own layered `InputHistory`: synchronous live session submissions above an older restored persisted snapshot.
- Clear both layers on supervisor context transitions and apply restored history below live entries without shifting active navigation/search.
- Keep secret input out of local history and persistence.
- Persistence requests, context tracking, submitted-line recording, and warning delivery belong to the supervisor/user-state boundary; shell receives history updates through `Shell::clear_history`/`Shell::restore_history`.

### 8. Notifications and side effects
- Determine focus/keypress state for notification policy.
- Send desktop notifications through terminal OSC sequences.
- Handle skipped/failed notifications without corrupting transcript/history.

### 9. Shell variables and title
- Track available shell variable names requested by shell bindings; apply values supplied by supervisor.
- Refresh terminal title and templates when vars/config/input change.
- Manage help content and shell-local display settings.

### Explicitly not shell’s job

- Owning engine, protocol, connection, GMCP state, script VM, or command dispatch.
- Owning the live `Transcript` instance or deciding retention/IDs; supervisor owns the transcript and `Transcript` owns binding/eviction.
- AI/search/scrollback query APIs.
- Persisting the transcript or user history database, owning user-state handles, querying/loading persisted history, or recording submitted lines.
- Deciding raw protocol diagnostics or wire replay.

## Overload assessment and natural seams

Agreed on both points.

Shell is overloaded in the broad sense: terminal lifecycle, input/editor, completion, prompt/secret state, config/template rendering, notices, notifications, user-state integration, shell vars, help, and transcript commit scheduling all sit behind one `Shell` trait.

But the commit-scheduler role is at the right layer **for now**:

- It depends on shell-owned live state: live prompt, prompt-echo policy, input leader/echo plan, script-output buffer, banner template, shell vars.
- Moving scheduling out now would drag those presentation policies along with it or create a back-and-forth between shell and supervisor for every line.
- Supervisor ownership of `Transcript` keeps storage/lifetime/AI queries out of shell; shell only decides when and in what order presentation intents become committed lines.

The natural seams if shell keeps growing:

1. **Terminal/view** — already mostly renderer/`ViewState`; split further only if a second renderer appears.
2. **Input/composer controller** — keymap, completion, history search, submission planning; could be its own crate/controller beyond `halbarad-input`.
3. **Prompt/secret/session policy** — overlaps engine `PromptPolicy`; `B-105` may simplify or move parts of this.
4. **Notifications** — could move to a supervisor-owned side-effect service if notification policy grows.
5. **User-state orchestration** — completed for persistence: query/record/warning plumbing lives in supervisor `HistoryCoordinator`; shell keeps only layered history presentation and receives restore/clear updates.
6. **Transcript commit scheduling** — keep in shell, but make it a cohesive internal commit helper/API (`ServerOutput`, `ServerPromptEcho`, `UserInput`, `ScriptOutput`, `ClientNotice`, `ClientBanner`) rather than leaving ordering scattered across `state.rs`, `submit.rs`, and `terminal_shell.rs`.

So: overloaded boundary, but not an overloaded responsibility worth prematurely splitting. `B-109` is the right place to audit it later, and making the commit scheduler explicit and centralized inside shell is the useful cleanup for now.
