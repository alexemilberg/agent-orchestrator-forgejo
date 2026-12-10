# Rust port

A from-scratch port of the Agent Orchestrator daemon to Rust, plus a slim
Electron app (orc) to drive it. It grows in small phases; each one ends with
something that runs. It replaces the old Go backend and Electron app, which
are no longer developed here: they are kept for reference as the
`legacy/agent-orchestrator` submodule (see the [top-level README](../README.md)).
Paths below that start with `backend/` or `frontend/` are in that submodule.

| Path | What it is |
| --- | --- |
| `crates/ao-daemon` | The daemon library: state paths, run file, single-instance lock, token guard, HTTP routes, projects, chat sessions (start, resume), the change stream |
| `crates/ao-acp` | An Agent Client Protocol client: JSON-RPC over an agent process's stdio |
| `crates/ao-claude` | Our own Claude Code driver: an ACP agent over Claude Code's headless stream-json protocol, served by `aors claude-acp` (see [Chat](#chat)) |
| `crates/ao-store` | SQLite storage: versioned migrations, projects, sessions and their conversations, the `change_log` and its live broadcast |
| `crates/aors` | The `aors` binary (`serve`, `status`, `version`, `claude-acp`); `fake-acp-agent`, a scripted ACP agent, and `fake-claude`, a scripted Claude Code, for tests and demos; the end-to-end tests (`tests/api.rs`), which run them |
| `desktop/` | Slim Electron + React supervisor (shadcn primitives, design tokens taken over from the old app) |
| `tools/release` | The port's own version: check and bump it (see [Releases](#releases)) |
| `crates/aors-desktop` | An experimental native (egui) version of the desktop app, with no Node or Chromium (see [Native app (egui)](#native-app-egui)) |

Crates for later phases are added when they are needed.

## Phases

- [x] **0. Scaffold.** `aors serve` on loopback with health probes, a
  token-guarded `/api/v1`, a run file and single-instance locking; the desktop
  app starts and supervises the daemon and shows its status.
- [x] **1. Projects.** `GET/POST /api/v1/projects`, `GET/DELETE
  /api/v1/projects/{id}`; SQLite with a `change_log` table and the SSE stream
  `GET /api/v1/events`; a project sidebar with add (native folder picker) and
  remove, kept current by the change stream.
- [x] **2. Chat with Claude Code over ACP.** Sessions run Claude Code over
  ACP (now through our own driver, `aors claude-acp`) in the project folder;
  spawn, list, end, conversation snapshot, send (queued in order),
  interrupt, approvals; the chat timeline, approval cards and composer. See
  [Chat](#chat).
- [x] **3. Durability.** Chats survive a daemon restart (or an agent crash):
  a message resumes the conversation through ACP `session/resume` (or
  `session/load`). Agent process trees end with the chat, and on Windows with
  the daemon however it ends (job objects). See [Chat](#chat) and
  [Process lifecycle](#process-lifecycle).
- [x] **4. Worktrees.** A git worktree and branch per session. See
  [Worktrees](#worktrees).

Since then: syntax-highlighted code blocks with language, wrap and copy;
model and permission pickers and a context-window ring in the composers (see
[Model, permissions and context](#model-permissions-and-context)); a Details
rail on the right of each chat, after the main app's session inspector: the
chat's status and current turn, its plan, the files it changed, its five latest
commands, edits and permission requests (a click scrolls the chat to that
step), and its branch and worktree. It is worked out from the conversation
snapshot, needs no endpoint of its own, and can be hidden or resized. Ctrl+B
(Cmd+B on macOS) shows or hides the project sidebar, Ctrl+Shift+B the Details
rail. The sidebar shows Claude's five-hour and weekly usage limits (see
[Usage limits](#usage-limits)).

Later, roughly in order: Codex (app-server protocol), effort and fast-mode
pickers, terminals, PR tracking (GitHub and Forgejo).

### API compatibility

Each endpoint the port implements uses the Go daemon's path and JSON shape from
`backend/internal/httpd/apispec/openapi.yaml`, including the error envelope
(`{error, code, message, requestId}`). The slim app can be built against the
Go daemon first and then pointed at this one, and one contract test suite can
run against both. Endpoints that exist only here (such as `GET /api/v1/daemon`)
are listed in this file.

| Endpoint | Auth | Notes |
| --- | --- | --- |
| `GET /healthz`, `GET /readyz` | none | `{status, service, pid, version}`, as the Go probes |
| `GET /api/v1/daemon` | token | Rust-only: version, pid, start time, home and data folders |
| `GET /api/v1/projects` | token | `{projects: ProjectSummary[]}`, active projects ordered by id |
| `POST /api/v1/projects` | token | `AddProjectInput` (`path`, `name`, `projectId`) → 201 `{project}` |
| `GET /api/v1/projects/{id}` | token | `{status: "ok", project}` |
| `DELETE /api/v1/projects/{id}` | token | Archives the registration; files are untouched. `{projectId, removedStorageDir: false}` |
| `GET /api/v1/agents/accounts[?refresh=true]` | token | `AgentAccountsResponse` with one account, `device-claude`: Claude Code's plan and usage limits. See [Usage limits](#usage-limits) |
| `GET /api/v1/events` | token | SSE change stream: `?after=<seq>\| `POST /api/v1/sessions` | token | `SpawnSessionRequest` (`projectId`, `prompt`, `displayName`, `harness`, `mode`) → 201 `{session, promptBytes, systemPromptBytes}` |
| `GET /api/v1/sessions[?project=]` | token | `{sessions: ControllersSessionView[]}`, newest first |
| `GET /api/v1/sessions/{id}` | token | `{session}` |
| `DELETE /api/v1/sessions/{id}` | token | Ends the chat: stops the agent, cancels open work. `{ok: true, sessionId}` |
| `GET /api/v1/sessions/{id}/conversation` | token | `ConversationSnapshotResponse`: turns, messages, activities (the whole conversation; no paging yet) |
| `POST /api/v1/sessions/{id}/conversation/messages` | token | `{text, clientMessageId}` → 202 `{duplicate, turnId, state}`; a repeated `clientMessageId` is not sent twice |
| `POST /api/v1/sessions/{id}/conversation/interrupt` | token | Cancels the running turn → 204 |
| `POST /api/v1/sessions/{id}/conversation/approvals/{requestId}/resolve` | token | `{decisionId}` (one of the offered option ids) → 204 |
|latest`, `Last-Event-ID`, `cursor` and `heartbeat` frames, `X-AO-Event-After` |

Projects follow the Go rules: the id comes from the folder name (accents
folded, other characters collapsed to `-`, falling back to `project`); a
derived id that is taken moves to `id1`, `id2`, ... while an explicit
`projectId` conflict is a 409; the folder must be the top of a Git repository
with at least one commit; the same folder under another spelling is a
duplicate; ids sharing their first 12 characters get distinct session
prefixes; `folderMissing` and `defaultBranch` (`auto` unless the cached remote
HEAD names one) are worked out when read. Error codes match too:
`PATH_REQUIRED`, `INVALID_PATH`, `INVALID_PROJECT_ID`, `DISPLAY_NAME_TOO_LONG`,
`NOT_A_GIT_REPO`, `PROJECT_UNBORN` (with `details.suggestedFix`),
`PATH_ALREADY_REGISTERED` and `ID_ALREADY_REGISTERED` (with
`details.existingProjectId` and `suggestedProjectId`), `PROJECT_NOT_FOUND`,
`INVALID_JSON`. Not supported yet, answered with `NOT_SUPPORTED`: workspace
projects (`asWorkspace`), clone preparation and per-project `config`.

The change stream uses the Go wire format and event envelope (`seq`,
`projectId`, `sessionId`, `type`, `payload`, `createdAt`). The Go daemon has no
project events (its app refetches after changing a project); the Rust daemon
emits two of its own so every window stays current:

| Event `type` | Payload |
| --- | --- |
| `project_created` | `{projectId, name, path}`, also for an archived project added again |
| `project_removed` | `{projectId}` |

A stream ends when the daemon shuts down, so it never holds the shutdown open;
the desktop app reconnects from its last `seq` and replays what it missed.

## Chat

A chat is a session that runs Claude Code over ACP in its own git worktree.
The daemon starts one agent process per chat and keeps it while the chat is
open; turns sent while one runs are queued and run in order.

**Launching Claude Code.** The daemon runs its own driver, `aors claude-acp`
(`crates/ao-claude`), one per chat: it speaks ACP to the daemon and drives
Claude Code directly through its headless protocol (`claude -p --input-format
stream-json --output-format stream-json`, with the Agent SDKs' stdio control
messages). No Node runtime and no adapter are involved. It drives your own
Claude Code (`CLAUDE_CODE_EXECUTABLE`): `AORS_CLAUDE_EXECUTABLE`, else
`claude` on `PATH`, else `~/.local/bin/claude`. It uses your Claude login;
the daemon stores none. `AORS_CLAUDE_ACP_COMMAND` runs any other program as
the agent instead (the scripted one below).

**Launching OpenCode.** A chat created with `"harness": "opencode"` runs
your own `opencode acp` (`AORS_OPENCODE_EXECUTABLE`, else `opencode` on
`PATH`, else `~/.opencode/bin/opencode`), which speaks ACP itself. OpenCode's
session modes are its agents, so the launch adds four primary agents to
`OPENCODE_CONFIG_CONTENT` (merged over yours): `ao-default`,
`ao-accept-edits`, `ao-auto` and `ao-bypass` (the only one with a rule,
`permission: "allow"`). The daemon answers the others' requests as the Go
driver did: in accept-edits it allows edits once, in auto everything OpenCode
asks about, so your deny rules still hold. Usage limits stay Claude Code's.

**Launching Cursor and Grok.** `"harness": "cursor"` runs your own
`cursor-agent acp` (`AORS_CURSOR_EXECUTABLE`, else `cursor-agent` on `PATH`,
else where its installer puts it) and `"harness": "grok"` your own `grok agent
stdio` (`AORS_GROK_EXECUTABLE`, else `grok` on `PATH`, else
`~/.grok/bin/grok`). Both speak ACP themselves, but their permission modes are
not ACP modes, so the daemon enforces Go's modes itself, as the Go drivers did:

| Mode | Cursor | Grok |
| --- | --- | --- |
| Manual | its `agent` mode | (default) |
| Accept Edits | `agent`; the daemon allows edits once | not offered |
| Auto | `--auto-review` | `_meta.autoMode` on the session |
| Plan Mode | its `plan` mode | not offered |
| Bypass Permissions | `--force`; the daemon allows always | `--always-approve` |

Flags and session `_meta` are fixed when the agent starts, so switching to or
from such a mode restarts a running agent: it stops, starts with the new
launch, and reopens the conversation (`session/load` for Cursor,
`session/resume` for Grok). A restart never cuts a turn short: while one runs or is
queued the change is refused with `CHAT_BUSY`. A chat whose agent is not
running just stores the mode and starts with it. Cursor keeps no session
before its first prompt and answers a load for one with "invalid params …
not found"; the daemon treats that as a lost conversation and, with no turns
to lose, starts a new one without a note. Cursor's own extension requests
(`_cursor/ask_question`, `_cursor/create_plan`, …) are answered "method not
found" for now.

What the Claude driver does, in the shapes the Node `claude-agent-acp` adapter used
(so the daemon and the old app's extensions see the same thing):

- streamed text and thinking; tool calls with titles, kinds and locations,
  Edit/Write diffs from Claude Code's structured patch; plans from TodoWrite
  and the TaskCreate/TaskUpdate/TaskList task list; permission prompts
  (`can_use_tool`), with plan mode's choices of mode when Claude asks to leave
  it; cancel (`interrupt`, called cancelled after 30 s if Claude Code hangs);
- `mode`, `model`, `effort` and `fast` options (the models and effort levels
  Claude Code lists, the current model being what it runs); slash commands;
- context usage: Claude Code's own estimate (`get_context_usage`) after each
  result, the real window from the start and after a model switch;
- `session/resume` (`--resume`), and Claude Code started again on the same
  conversation (with its settings) after it crashes; chat titles and
  `session/load` replay from Claude Code's transcript
  (`<CLAUDE_CONFIG_DIR or ~/.claude>/projects/<folder>/<id>.jsonl`);
- what orc's patches added to the adapter: a result settles the prompt it
  names, so a cycle Claude Code runs on its own (a finished background task's
  notification) neither ends nor hangs a turn; a turn that goes idle without
  a result fails instead of staying "Working"; compaction is reported as
  `session_info_update` `_meta["ao/compaction"]` (started, completed with the
  tokens it freed, failed), not reply text; `_ao/session/background_tasks`,
  `background_task_output`, `stop_background_task` and `can_hibernate`.

Not carried over: steering (`_session/steering`) and the session-failure
extension (retry details), which the Rust daemon does not use. The driver is
the only way a chat runs Claude Code: orc no longer uses or ships the Node
adapter.

To try the UI without spending tokens, point the daemon at the scripted agent:

```bash
cd rust && cargo build
AORS_CLAUDE_ACP_COMMAND="$PWD/target/debug/fake-acp-agent" npm start --prefix desktop
```

The same binary plays OpenCode, Cursor and Grok when run as they are (`opencode
acp`, `cursor-agent acp`, `grok agent stdio`): point
`AORS_OPENCODE_EXECUTABLE`, `AORS_CURSOR_EXECUTABLE` or `AORS_GROK_EXECUTABLE`
at `$PWD/target/debug/fake-acp-agent`. A prompt containing "flags" answers
with how it was launched.

Or keep the real driver and script Claude Code itself:

```bash
AORS_CLAUDE_EXECUTABLE="$PWD/target/debug/fake-claude" npm start --prefix desktop
```

It replays stream-json scenarios (`crates/aors/fake-claude/scenarios`) by
prompt: "permission" (a Write that asks first), "edit", "plan" (enters plan
mode, then asks to leave it), "tasks", "background" (a background shell),
"compact", "notice" (a cycle of its own before the answer), "noresult",
"slow", "fail", "exit", anything else
thinks, reads README.md and echoes the prompt. With `CLAUDE_CONFIG_DIR` set it
keeps transcripts there (titles, `session/load`); it never writes to the real
`~/.claude`.

`fake-acp-agent` answers by prompt: "permission" asks before an edit, "slow" streams until
stopped, "fail" errors, "exit" crashes mid-turn, "child" starts a long-lived
child process (to test cleanup), anything else thinks, reads a file and
echoes the prompt; in a resumed conversation replies start with "(resumed)".
Its session bookkeeping lives in the temp directory, outside the chat's
worktree, so it is not uncommitted work.

**What is stored**, in the Go shapes: one conversation per chat (its id is the
session id) with turns, messages and activities that share one `sequence`;
in-place changes (streamed text, a tool finishing) bump `revision`. ACP updates
map as the Go driver maps them: assistant text becomes a streaming message;
thoughts a `reasoning` activity; tool calls an activity by tool kind
(`execute` → `command`, `edit`/`delete`/`move` → `file_change`, `think` →
`reasoning`, everything else `mcp_tool`); plans one `plan` activity per turn;
`session_info_update` names the chat unless you named it;
`session/request_permission` a pending `approval` activity with the agent's
options, answered through the resolve endpoint.

**Events** are the Go ones: `session_created` (`{id, sessionId, projectId}`)
and `session_updated` (`{id, sessionId, conversationId, activity,
isTerminated}`) for every change to a chat or its conversation. Streamed text
is written as it arrives but announced at most every 100 ms; an open chat
refetches its snapshot on each event (coalesced to one request at a time).

Error codes as in Go: `PROJECT_ID_REQUIRED`, `PROJECT_NOT_FOUND`,
`UNKNOWN_HARNESS`, `SESSION_NOT_FOUND`, `SESSION_TERMINATED`,
`CHAT_MESSAGE_EMPTY`, `CHAT_NO_ACTIVE_TURN`, `CHAT_DECISION_REQUIRED`,
`CHAT_DECISION_NOT_OFFERED`, `CHAT_REQUEST_NOT_PENDING`,
`CHAT_DRIVER_UNAVAILABLE` (the agent is not running); plus Rust-only
`MODE_NOT_SUPPORTED` (only `chat`) and `PROJECT_FOLDER_MISSING`. Creating a
chat fails with `WORKTREE_CREATE_FAILED` when its worktree cannot be made;
resuming one whose folder and branch are both gone fails with
`WORKTREE_MISSING`.

**Resuming.** A chat without a running agent (the daemon restarted, the
agent crashed or never started) that has not been ended accepts messages: the
first one starts the agent again. If the agent had opened a conversation, it
is reopened with `session/resume` when the agent advertises it (no replay;
our driver does), else with `session/load`, whose replayed history is
dropped because the daemon already has it. If the agent no longer has the
conversation (`-32002`, resource not found) or cannot reopen one, a new
conversation starts and a `system` activity says the earlier messages are not
available to it. After a restart, chats that had an agent conversation are
shown idle and hibernated (`hibernatedAt`, snapshot controller
`hibernated`); turns that were running are marked `interrupted`
(`DAEMON_RESTARTED`). Several messages at once start one agent.

**Not yet** (later phases): effort and fast-mode pickers; compacting;
attachments, steering, editing and branching turns; conversation paging;
hibernating idle chats on purpose; other agents.

### Model, permissions and context

Claude Code advertises its settings as ACP `configOptions` (a `mode` select
for its permission modes, a `model` select, and others). The daemon stores
each chat's catalog, the model and mode the chat runs with, and the context
usage from `usage_update` (migration 6), and answers in the Go shapes:

- `POST /api/v1/sessions` takes `model`, `permissionMode` (`default`,
  `accept-edits`, `auto`, `bypass-permissions`) and, Rust-only, `planMode`;
  they are checked against what the agent last offered and applied with
  `session/set_config_option` when it starts.
- `GET /api/v1/sessions/{id}/conversation/models` and `GET
  /api/v1/agents/{claude-code,opencode,cursor,grok}/models` (for a new chat, from that
  agent's most recently reported catalog): `{models, selected, permissionModes}`;
  `permissionModes` (Rust-only) lists the agent's modes in Go terms.
- `PATCH /api/v1/sessions/{id}/conversation/settings` with `model`,
  `approvalMode`, `planMode`: applied to a running agent at once, otherwise
  stored and applied when it next starts (after a restart the resumed agent
  gets the chat's settings back). Plan mode is one of Claude Code's modes,
  so naming an approval mode leaves it unless `planMode: true` is sent too.
  A Cursor or Grok mode that launches differently restarts the agent (see
  above). Errors: `INVALID_APPROVAL_MODE`, `MODEL_NOT_OFFERED`,
  `PERMISSION_MODE_NOT_OFFERED`, `CHAT_SETTINGS_FAILED`, `CHAT_BUSY`,
  `CHAT_RESTART_FAILED`.
- The conversation snapshot carries `settings` and `usage` (`contextUsed`,
  `contextWindow`; null until reported). The agent changing mode on its own
  (`current_mode_update`, leaving plan mode) is recorded.

Go's approval modes map to Claude Code's `default`, `acceptEdits`, `auto`,
`bypassPermissions` and `plan`; its `dontAsk` has no Go name and is not
offered. For OpenCode they map to the `ao-*` agents above and its own `plan`
agent (its `build` and your agents are not offered), shown under the same
names. Cursor's and Grok's are Go's own (the table above). The slim app's
composers show the agent (all but Codex run so far; it is listed as coming
later), model and permission pickers, and a
ring for the context window that turns amber at 70% and red at 90%.

### Usage limits

`GET /api/v1/agents/accounts` reads the user's own Claude Code login the way
the Go daemon's `agentaccount` adapter does: it starts `claude
--output-format stream-json --verbose --input-format stream-json` (the same
executable chats use) in the temp folder and sends Claude Code's own
`get_usage` control request. The CLI reads the limits with its login; the
daemon never sees a token, and the request costs none. The answer is the Go
`AgentAccountsResponse` with one account, `device-claude`: `signedIn`,
`plan`, and `limits.windows` (`five_hour` "Session (5h)", `seven_day`
"Weekly", and any `seven_day_opus`, `seven_day_sonnet` or `model:<name>`
weeks the plan has), each with `usedPercent` and `resetsAt`.

A reading is kept for a minute, and callers that arrive while one is being
taken share it; `?refresh=true` asks again unless the reading is under ten
seconds old. A failed read keeps the last good one and says why in `problem`.
While the stored login (`~/.claude/.credentials.json`, or
`CLAUDE_CONFIG_DIR`) has an expired access token that its refresh token can
still renew, the daemon does not start Claude Code at all: the refresh token
is single-use, and a probe racing a chat's own renewal could sign the user
out. The next chat renews it. macOS keeps the login in the keychain, which is
not read, so there this guard does not apply yet.

The sidebar shows the windows above the daemon status: percent used, time to
reset (the exact time on hover) and a bar that turns amber at 75% and red at
100%, as in the main app. It reads them on start, every minute while the
window is visible and when it comes back into view; the refresh button asks
again now.

## Worktrees

Each chat works in `<data>/worktrees/<project id>/<session id>`, on a new
branch `orchestrator/<session id>` (`-2`, `-3`, ... when that name is taken).
The branch starts from the repository's default: the cached `origin/HEAD`, or
`origin`'s HEAD when nothing is cached, fetched first so the chat starts from
the latest commit. A repository with no remote starts from the project's
current branch (or commit). The project folder itself is never checked out
onto the session branch.

While the worktree is created the session's `displayStatus` is "Preparing the
worktree" and its `workspace` is `{kind: "worktree", state: "preparing", note:
"Preparing the worktree"}`. Once it is ready, `workspace.state` is `ready` and
the session also reports Go's `branch`, `workspacePath`, `diffBaseRef` and
`diffBaseSha` (`workspace.base` is `{ref, sha}`). A chat from before worktrees
reports `workspace.kind` `project`.

Sending a message after the worktree folder was deleted checks the branch out
again. Ending a chat removes the worktree and stores the result on
`workspace`: `state` `removed`, or `kept` with note `uncommitted changes` when
modified or untracked files were left. The branch is deleted only when it
still points at `diffBaseSha`; commits on it stay, and the note is then "The
branch was kept". The slim app shows the branch beside the chat title, and
after a chat ends it says whether the worktree was removed or kept, with an
Open folder button when the folder is still there. A worktree that cannot be
created leaves the chat exited, with the git error in `provisionError` and
`workspace.note`, and the spawn answers `WORKTREE_CREATE_FAILED`.

## Running it

Requires a stable Rust toolchain (1.89 or newer) and Node 24 or newer.

```bash
cd rust
cargo build
cargo test --workspace

./target/debug/aors serve            # foreground, http://127.0.0.1:3301
./target/debug/aors status           # exit 0 running, 3 not running
```

The desktop app starts its own daemon from `rust/target/debug` (or
`target/release`) on a free port:

```bash
cd rust/desktop
npm ci
npm start
```

Rust binaries do not live in `src/bin/` (the old app's root `.gitignore`
ignored every `bin/` folder): they are explicit `[[bin]]` targets elsewhere
(e.g. `crates/aors/fake-agent/main.rs`).

Checks mirrored in CI (`.github/workflows/rust.yml`):

```bash
cd rust && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cd rust/desktop && npm run typecheck && npm test && npm run build:renderer
```

Test chat behaviour against `fake-acp-agent`: it needs no login and costs no
tokens, and the end-to-end tests and the db-flow tool (below) use it. A check
with the real Claude Code spends the user's tokens: keep it to one short
prompt that uses no tools, in a throwaway `AORS_HOME` and repository.

To look at the renderer without Electron, run `npx vite --config
vite.renderer.config.ts` in `rust/desktop` and open it with
`?daemon=ready`, `?daemon=starting` or `?daemon=failed` (add `&projects=0` for the
first-run state): in a plain browser
during development it uses a fake bridge with an in-memory daemon.

To see what the daemon writes to its database, and when, through one chat's
life, run `node rust/tools/db-flow/run.mjs`. It records a real run with the
fake agent and writes `rust/target/db-flow/database-flow.html`; see
[tools/db-flow](tools/db-flow/README.md).

## Native app (egui)

`crates/aors-desktop` is an experimental native version of the desktop app,
written in egui (eframe, OpenGL through glow), with no Node or Chromium. It
matches the Electron app as it was before chat tabs, diff tabs, chat windows,
folded turns and the turn file list: the sidebar (projects, their chats, End
chat), the home and project pages, the new-chat composer, the chat with
markdown replies (highlighted code with wrap and copy, a streamed-word fade),
permission requests, the composer's model and permission pickers and context
ring, and the resizable Details rail. It uses the main app's dark tokens,
Geist fonts and Lucide icons (bundled with their licences).

It supervises its own daemon as the Electron app does (`aors serve --port 0
--exit-on-stdin-close`, token in `AORS_TOKEN`), using the `aors` beside its
own executable or `AORS_BIN`. Debug builds use `~/.ao/rust/dev`, release
builds `~/.ao/rust`; its few layout choices (sidebar, expanded projects, the
Details rail's width) live in `desktop.json` there, and it keeps no eframe
persistence. It is one native process, so the token never leaves its memory
and there is no renderer boundary to guard; links in replies open in the
system browser, `https:` only.

```bash
cd rust
cargo build --release
./target/release/aors-desktop        # debug builds are much slower to draw
AORS_CLAUDE_ACP_COMMAND="$PWD/target/release/fake-acp-agent" ./target/release/aors-desktop   # no tokens
```

On Linux it loads X11 or Wayland at run time, so building needs no system
packages. PowerShell fences render plain (the bundled grammars have none).

To check it without clicking through it, run it against a scratch
`AORS_HOME` with these set (development aids; nothing sets them by default):

| Variable | Effect |
| --- | --- |
| `AORS_DESKTOP_OPEN` | The page to open once the lists load: `project:<id>`, `session:<id>` or `session:latest` |
| `AORS_DESKTOP_SCREENSHOT` | Save a PNG of the window to this path |
| `AORS_DESKTOP_SCREENSHOT_AFTER` | Seconds to wait before the screenshot (default 3) |
| `AORS_DESKTOP_EXIT_AFTER_SCREENSHOT` | Close the app once the screenshot is saved |
| `AORS_DESKTOP_CLICKS` | Clicks to feed into the window, `x,y;x,y` in points, one a second from 4 s. A press lands on what was under the pointer the frame before, so click a hover-only control (such as End chat) twice: the first click moves the pointer there |

## Releases

The port has its own version, separate from the fork's desktop app: the cargo
workspace version in `Cargo.toml` (and its crates in `Cargo.lock`) and
`desktop/package.json` (and its lock file) must agree, which CI checks.
Releases are GitHub Releases tagged `orc-v<version>`, never `v<version>`, and
are never marked "Latest", so they stay out of the fork's in-app updater.

To release, bump the version in a PR and merge it:

```bash
node rust/tools/release/version.mjs              # print the version
node rust/tools/release/version.mjs set 0.2.0    # or 0.2.0-beta.1 for a pre-release
node rust/tools/release/version.mjs check        # what CI runs
```

Once the `Rust port` workflow passes on main, `.github/workflows/rust-release.yml`
builds the version if `orc-v<version>` does not exist yet and publishes it; a
push that changes no version releases nothing. It can also be run by hand from
the Actions tab for any ref whose version has no release.

**Windows x64:** an unsigned NSIS installer,
`orc-<version>-windows-x64-setup.exe` (`desktop/makers/maker-nsis.ts`, a slim
copy of the old app's `frontend/makers/maker-nsis.ts`). It installs per user,
by default into `%LOCALAPPDATA%\Programs\orc`, with shortcuts and an
uninstaller; app state stays in `~/.ao/rust`. The packaged app carries the
release `aors.exe` in its resources folder (`desktop/scripts/prepare-package.mjs`
builds it); it is also the Claude Code driver, so no Node runtime or ACP
adapter ships. Only Chromium's `en-US` locale ships. Claude Code itself is not bundled.

**Linux x64:** an unsigned AppImage, `orc-<version>-linux-x86_64.AppImage`
(`desktop/makers/maker-appimage.ts`), built on Ubuntu 22.04 so it runs on that
glibc or newer. It is one self-contained executable: `chmod +x` it and run it,
nothing to install. It carries the release `aors` the same way and needs FUSE 2
(`libfuse2`, `fuse2`) to mount itself, or `--appimage-extract-and-run`.

To build locally, on the target OS (Node 24: Electron Forge 7 cannot package on
Node 26):

```bash
cd rust/desktop
npm ci
npm run make        # out/make/orc-<version>-windows-x64-setup.exe on Windows,
                    # out/make/orc-<version>-linux-x86_64.AppImage on Linux
```

A local build does not update itself unless `ORC_RELEASE_REPO=<owner>/<repo>` is
set for `npm run make` (see Updates).

**Updates.** An installed orc updates itself (Windows from 0.2.0, the Linux
AppImage from its first release; `desktop/src/main/updater.ts`,
electron-updater). GitHub's "Latest" release belongs to the fork's own desktop
app, so orc lists the repository's releases, takes the newest `orc-v*` one that
has this platform's feed (pre-releases only for a pre-release build), and reads
that feed, which `tools/release/feed.mjs` writes: `latest.yml` for Windows,
`latest-linux.yml` for Linux. It checks 15 seconds after launch, every four
hours, and from the sidebar footer. The download runs in the background, and
the installer's SHA-512 is checked against the feed; the builds are unsigned,
so there is no publisher check. The footer then offers "Restart to update",
which stops the daemon and installs silently (Windows) or replaces the
AppImage file in place (Linux; no root needed); otherwise the update installs
when the app quits. An AppImage whose file name carries a version is replaced
by the new version's file name; rename it without one (e.g. `orc.AppImage`)
to keep a fixed path for launchers. Its cache lives in `~/.ao/rust/updater`. Only builds with
`ORC_RELEASE_REPO` baked in update (the release workflow sets it); local and
development builds do not.

## Where state lives

Everything is under `~/.ao/rust`, separate from the Go daemon's `~/.ao/data`
and `~/.ao/running.json`, so both can run side by side (the Go daemon on 3001,
this one on 3301).

| Path | Contents |
| --- | --- |
| `~/.ao/rust/running.json` | `{pid, port, startedAt, version, token}`; owner-only on Unix |
| `~/.ao/rust/aors.lock` | Single-instance lock, held by the OS while the daemon runs |
| `~/.ao/rust/data/aors.db` | The SQLite database (WAL mode): projects, chats and their conversations; schema version in `PRAGMA user_version`. A database from a newer `aors` is refused, not downgraded |
| `~/.ao/rust/data/worktrees/` | Per-chat git worktrees, `<project id>/<session id>` |
| `~/.ao/rust/logs/daemon.log` | Daemon stderr, when started by the desktop app |
| `~/.ao/rust/desktop.json` | The native (egui) app's layout choices; `~/.ao/rust/dev/desktop.json` for its debug builds |
| `~/.ao/rust/electron/` | The packaged desktop app's Electron profile |
| `~/.ao/rust/updater/` | The packaged app's updater: downloaded updates and its `app-update.yml` |
| `~/.ao/rust/dev/` | Development desktop runs: their own daemon home and Electron profile (`dev/electron`) |

| Variable | Default | Effect |
| --- | --- | --- |
| `AORS_HOME` | `~/.ao/rust` (desktop dev: `~/.ao/rust/dev`) | Moves all daemon state; must be absolute |
| `AORS_PORT` | `3301` | `aors serve` port; `0` picks a free one |
| `AORS_TOKEN` | random per start | Bearer token for `serve`, at least 32 characters; read from the environment so it never appears on a command line |
| `AORS_BIN` | cargo build output | Desktop app: the `aors` binary to run |
| `AORS_DEV_ELECTRON_DIR` | `~/.ao/rust/dev/electron` | Desktop app, development only: the Electron profile |
| `AORS_CLAUDE_ACP_COMMAND` | unset | Run this program as the chat agent instead of Claude Code (e.g. `fake-acp-agent`) |
| `AORS_CLAUDE_EXECUTABLE` | `claude` on `PATH`, then `~/.local/bin/claude` | The Claude Code the driver drives |
| `AORS_OPENCODE_EXECUTABLE` | `opencode` on `PATH`, then `~/.opencode/bin/opencode` | The OpenCode that OpenCode chats run (`opencode acp`) |
| `AORS_CURSOR_EXECUTABLE` | `cursor-agent` on `PATH`, then its installer's location | The Cursor Agent that Cursor chats run (`cursor-agent acp`) |
| `AORS_GROK_EXECUTABLE` | `grok` on `PATH`, then `~/.grok/bin/grok` | The Grok Build that Grok chats run (`grok agent stdio`) |
| `AORS_CLAUDE_TRACE` | unset | `aors claude-acp`: append every line Claude Code writes to this file (debugging, recording scenarios) |
| `RUST_LOG` | `info` | Daemon log filter |

`AORS_HOME` deliberately does not reuse `AO_DATA_DIR`, so a shell set up for the
Go daemon never points the Rust daemon at the Go database.

## Security model

- The daemon binds `127.0.0.1` only.
- Every `/api/v1` request needs `Authorization: Bearer <token>`, compared in
  constant time; that includes unknown routes, so route names do not leak.
- A request with an `Origin` header is refused (403), token or not: browser
  pages cannot reach the API (no CSRF, no DNS rebinding).
- The renderer has no token and never calls the daemon. It asks the main
  process over IPC (`window.aors`); the main process accepts only its own
  window, checks the method and that the path is a plain `/api/v1/...` path
  (no dot segments, encoded slashes or absolute URLs), and adds the token.
- The window is sandboxed with context isolation, blocks navigation and
  pop-ups, and built pages carry a strict Content-Security-Policy.

## Process lifecycle

The desktop app spawns `aors serve --port 0 --exit-on-stdin-close`, hands it a
fresh token in `AORS_TOKEN`, and waits for one JSON line on stdout:
`{"event":"ready","pid":…,"port":…,"version":"…"}`. On quit it closes the
daemon's stdin, and the daemon drains requests and removes its run file
(killed after 3 seconds if it does not stop). If the app dies without
quitting, the daemon still stops: on Unix its stdin reaches end-of-file; on
Windows, Node puts children in a job object that ends them with the app. A
daemon ended that way leaves its run file behind: `aors status` reports it as
stale, and the next start replaces it. The single-instance lock is released by
the OS either way.

**Agent processes.** Each chat's agent (`aors claude-acp`, and
the Claude Code and tools it starts) runs as one unit:

- Windows: inside a job object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`,
  started suspended so every descendant joins it. Ending the chat ends the
  whole tree, and so does the daemon ending in any way, a crash included:
  the OS closes the job handle.
- Unix: as a process-group leader; ending the chat signals the group. If the
  daemon is killed, the agent sees its stdin close and exits; processes the
  agent started may outlive it there (not yet handled).

On Windows, Defender scans each freshly built `aors.exe` the first time it
runs, which can delay that one start by up to about 20 seconds. Later starts
take milliseconds.
