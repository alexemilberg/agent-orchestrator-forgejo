# orc

orcd, a from-scratch Rust daemon, plus orc, a slim Electron app that drives
it. It grows in small phases; each one ends with
something that runs. It replaces the old Go backend and Electron app, which
are no longer developed here: they are kept for reference as the
`legacy/agent-orchestrator` submodule (see the [top-level README](../README.md)).
Paths below that start with `backend/` or `frontend/` are in that submodule.

| Path | What it is |
| --- | --- |
| `crates/orc-daemon` | The daemon library: state paths, run file, single-instance lock, token guard, HTTP routes, projects, chat sessions (start, resume), the change stream |
| `crates/orc-acp` | An Agent Client Protocol client: JSON-RPC over an agent process's stdio |
| `crates/orc-claude` | Our own Claude Code driver: an ACP agent over Claude Code's headless stream-json protocol, served by `orcd claude-acp` (see [Chat](#chat)) |
| `crates/orc-store` | SQLite storage: versioned migrations, projects, sessions and their conversations, the `change_log` and its live broadcast |
| `crates/orcd` | The `orcd` binary (`serve`, `status`, `version`, `claude-acp`); `fake-acp-agent`, a scripted ACP agent, and `fake-claude`, a scripted Claude Code, for tests and demos; the end-to-end tests (`tests/api.rs`), which run them |
| `desktop/` | Slim Electron + React supervisor (shadcn primitives, design tokens taken over from the old app) |
| `tools/release` | The port's own version: check and bump it (see [Releases](#releases)) |

Crates for later phases are added when they are needed.

## Phases

- [x] **0. Scaffold.** `orcd serve` on loopback with health probes, a
  token-guarded `/api/v1`, a run file and single-instance locking; the desktop
  app starts and supervises the daemon and shows its status.
- [x] **1. Projects.** `GET/POST /api/v1/projects`, `GET/DELETE
  /api/v1/projects/{id}`; SQLite with a `change_log` table and the SSE stream
  `GET /api/v1/events`; a project sidebar with add (native folder picker) and
  remove, kept current by the change stream.
- [x] **2. Chat with Claude Code over ACP.** Sessions run Claude Code over
  ACP (now through our own driver, `orcd claude-acp`) in the project folder;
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
| `GET /api/v1/daemon` | token | Rust-only: version, pid, start time, home and data folders, and `features`: what an older daemon would ignore silently (`firstMessageAttachments`: `POST /sessions` takes images and files; `bots`: it has [Bots](#bots)) |
| `GET /api/v1/projects` | token | `{projects: ProjectSummary[]}`, active projects ordered by id |
| `POST /api/v1/projects` | token | `AddProjectInput` (`path`, `name`, `projectId`, `clonePreparationId`) → 201 `{project}` |
| `POST /api/v1/projects/clone` | token | `CloneProjectInput` (`remoteUrl`, `destinationParent`, `name`, `projectId`) → 201 `{project}`: clones on the daemon's machine, then registers. See [Cloning a project](#cloning-a-project) |
| `POST /api/v1/projects/clone/check` | token | `CloneProjectInput` → `{remoteUrl, path, exists, canUseExisting}`, without touching the network |
| `POST /api/v1/projects/clone/prepare` | token | `CloneProjectInput` → `{path, remoteUrl, preparationId}`: clones without registering |
| `POST /api/v1/projects/clone/prepare/stream` | token | The same as SSE: `data: {"progress": {phase, attempt, percent}}` frames, then one `{"result": …}` or `{"error": …}` |
| `POST /api/v1/projects/clone/cleanup` | token | `{path, preparationId, keepCheckout}` → 204: removes an unregistered prepared clone, or keeps it and drops orc's claim |
| `GET /api/v1/fs/dirs[?path=]` | token | `{path, parent, entries: [{name, path, gitRepo}], truncated}`: the subfolders of a folder on the daemon's machine (home by default), without dotted names, at most 500 |
| `GET /api/v1/projects/{id}` | token | `{status: "ok", project}` |
| `DELETE /api/v1/projects/{id}` | token | Archives the registration; files are untouched. `{projectId, removedStorageDir: false}` |
| `GET /api/v1/agents/accounts[?refresh=true]` | token | `AgentAccountsResponse` with one account, `device-claude`: Claude Code's plan and usage limits. See [Usage limits](#usage-limits) |
| `GET /api/v1/events` | token | SSE change stream: `?after=<seq>\|latest`, `Last-Event-ID`, `cursor` and `heartbeat` frames, `X-Orc-Event-After` |
| `POST /api/v1/sessions` | token | `SpawnSessionRequest` (`projectId`, `prompt`, `displayName`, `harness`, `mode`) → 201 `{session, promptBytes, systemPromptBytes}`. Rust-only `kind`: `code` (the default) or `chat` for a plain chat: no `projectId` and no worktree, id `chat-<n>`, run in `<data>/chats/<id>` (removed when the chat ends), `workspace.kind` `chat`, `projectId` `""`. Its Claude Code has web search, web fetch and Read (attached files only; the driver refuses any other) as its only tools, and a chat system prompt; only `claude-code` runs plain chats (400 `HARNESS_NOT_SUPPORTED`); another `kind` is 400 `KIND_NOT_SUPPORTED`. Rust-only `attachments` and `files` go with the first message, as in `.../conversation/messages`; `prompt` may then be left out. Rust-only `timeZone` and `locale` as in `.../conversation/messages` |
| `GET /api/v1/sessions[?project=]` | token | `{sessions: ControllersSessionView[]}`, newest first |
| `GET /api/v1/sessions/{id}` | token | `{session}` |
| `DELETE /api/v1/sessions/{id}` | token | Ends the chat: stops the agent, cancels open work. `{ok: true, sessionId}` |
| `POST /api/v1/sessions/{id}/done`, `DELETE .../done` | token | Rust-only: marks the chat done (the desktop calls it archived) or reopens it → `{session}`. Only a label: the agent keeps running, and a message reopens the chat. It calls off a scheduled end (`.../finish`): the two are exclusive. While set the view has `doneAt`, and `status` is `done` unless the agent is working or asking. An ended chat cannot be marked done (409 `SESSION_TERMINATED`) |
| `POST /api/v1/sessions/{id}/finish`, `DELETE .../finish` | token | Rust-only: marks the chat done for good, or takes that back → `{session}`. It clears `doneAt`: the two are exclusive, so taking it back leaves an open chat. Nothing stops yet: the view gets `endsAt` (12 hours on; marking again keeps the first time) and `status` is `done` unless the agent is working or asking. Every minute the daemon ends chats whose `endsAt` has passed, as `DELETE /sessions/{id}` does (the agent stops, the worktree is cleaned up), also those that came due while it was down; a message or `DELETE` racing the sweeper wins. A message clears `endsAt`. An ended chat keeps `displayStatus` `Terminated` (the desktop shows Done). An ended chat cannot be finished (409 `SESSION_TERMINATED`) |
| `GET /api/v1/sessions/{id}/conversation` | token | `ConversationSnapshotResponse`: turns, messages, activities (the whole conversation; no paging yet) |
| `GET /api/v1/sessions/{id}/pr[?refresh=true]` | token | The pull requests attached to the chat → `{sessionId, prs, linkedPrs: [], problem?}`, as last read; see [Pull requests](#pull-requests). `refresh` first asks their hosts and attaches those opened from the chat's branch; what could not be asked is the `problem` (`{code, message}`), with `prs` as known before |
| `POST /api/v1/sessions/{id}/pr`, `DELETE .../pr?url=` | token | Rust-only: attaches a pull request, `{pr}` being its link, `#12` (in the chat's repository) or `owner/name#12`, or detaches one → as `GET`. 400 `INVALID_PR_REFERENCE` or `PR_URL_UNSUPPORTED`, 404 `PR_NOT_FOUND` or `PR_NOT_ATTACHED`, 409 `NO_FORGE_REMOTE`, `FORGE_CLI_MISSING` or `FORGE_NOT_SIGNED_IN`, 502 `FORGE_FAILED` |
| `GET /api/v1/sessions/{id}/workspace/git` | token | Rust-only: what git says about the chat's folder → `{branch?, base?: {ref, sha}, files, filesTotal, commits, commitsTotal}`. `files` are the uncommitted ones (`{path, oldPath?, status, additions?, deletions?}`; `status` is `added`, `modified`, `deleted`, `renamed`, `untracked` or `conflicted`; 500 at most). `commits` are those the base does not have, newest first, as a pull request would list them (`{sha, subject, author, at, additions, deletions}`; 200 at most). The base is the branch the chat started from as last fetched; nothing is fetched here. 409 `WORKTREE_MISSING` without a worktree |
| `GET /api/v1/sessions/{id}/workspace/git/file?path=` | token | Rust-only: one uncommitted file at `HEAD` and now → `{path, status?, oldText?, newText?, omitted?}`. Without `status` it has no uncommitted change. `omitted`: binary, or over 1 MiB |
| `GET /api/v1/sessions/{id}/workspace/git/commit?sha=` | token | Rust-only: one commit against its first parent → `{sha, subject, author, at, additions, deletions, body, merge, files, filesTotal}`, `files` as above. `sha` is a hex id of 7 characters or more, not a ref; 404 `COMMIT_NOT_FOUND` otherwise |
| `GET /api/v1/sessions/{id}/workspace/git/commit/file?sha=&path=` | token | Rust-only: one file before and after a commit, shaped as `.../git/file` |
| `POST /api/v1/sessions/{id}/conversation/messages` | token | `{text, clientMessageId, attachments?, files?}` → 202 `{duplicate, turnId, state}`; a repeated `clientMessageId` is not sent twice. `attachments` are images (`[{mimeType, data}]`, base64; PNG, JPEG, GIF or WebP; up to 10, 5 MiB each), sent to the agent ahead of the text; a message may be images alone. The snapshot lists a message's images as `content: [{type: "image", mimeType}]`. Rust-only `files` are ids of uploaded files (100 MB together, and at most 10 with the images); the snapshot lists them as `files: [{id, name, size}]`. Rust-only `timeZone` (IANA) and `locale` (`sv-SE`) are the sender's; see [When a message was sent](#when-a-message-was-sent) |
| `POST /api/v1/attachments?name=` | token | Rust-only: uploads a file of any type, its bytes as the body (50 MB at most) → 201 `{file: {id, name, size}}`. A message then names it by id. See [Attached files](#attached-files) |
| `GET /api/v1/sessions/{id}/conversation/messages/{messageId}/images/{index}` | token | Rust-only: one image of a message → `{mimeType, data}` |
| `POST /api/v1/sessions/{id}/conversation/interrupt` | token | Cancels the running turn → 204 |
| `POST /api/v1/sessions/{id}/conversation/approvals/{requestId}/resolve` | token | `{decisionId}` (one of the offered option ids) → 204; Rust-only `answers` for a question request (see Questions below) |
| `GET /api/v1/schedules[?project=]` | token | Rust-only: `{schedules: Schedule[]}`, oldest first. See [Schedules](#schedules) |
| `POST /api/v1/schedules` | token | Rust-only: `{projectId, prompt, cron \| runAt, timezone?, name?, sessionId?, harness?, model?, permissionMode?, planMode?, enabled?}`, or `{kind: "chat", prompt, …}` without `projectId` for plain chats, or `{kind: "bot", sessionId, prompt, …}` for a bot's [routine](#bots) → 201 `{schedule}` |
| `GET /api/v1/schedules/{id}`, `PATCH`, `DELETE` | token | Rust-only: `{schedule}`; `PATCH` takes the same fields but `projectId` and `sessionId` → `{schedule}`; `DELETE` → 204 (its runs go too) |
| `POST /api/v1/schedules/{id}/run` | token | Rust-only: fires it now, off its timetable (`nextRunAt` is kept) → 202 `{run}` |
| `GET /api/v1/schedules/{id}/runs[?limit=]` | token | Rust-only: `{runs: [{id, scheduleId, status, sessionId?, dueAt, firedAt, note?}]}`, newest first (20 by default, 200 at most) |
| `GET /api/v1/bots` | token | Rust-only: `{bots: Bot[]}`. See [Bots](#bots) |
| `POST /api/v1/bots` | token | Rust-only: `{name, role?, instructions?, color?, shape?}` → 201 `{bot}` |
| `GET /api/v1/bots/{id}`, `PATCH`, `DELETE` | token | Rust-only: `{bot}`; `PATCH` takes the same fields, `pinned` and `readSequence` (how far the user has read; it only moves forward) → `{bot}`; `DELETE` ends the bot and its tasks and removes its folder and all that was said in them (Claude Code's own transcripts stay, until it clears them) |
| `GET /api/v1/bots/{id}/tasks` | token | Rust-only: `{tasks: [{id, botId, title, instructions, state, createdAt, finishedAt?, result?, step?, approvals?}]}`, newest first; `state` is `running`, `completed`, `failed` or `stopped` |
| `GET /api/v1/bots/{id}/plugins` | token | Rust-only: `{plugins: [{id, name, about, fields, added, settings?, problem?}]}`: every plugin there is, with the bot's `settings` if it has it, and why it cannot work here (`problem`) |
| `PUT /api/v1/bots/{id}/plugins/{plugin}`, `DELETE` | token | Rust-only: `{settings}` gives the bot the plugin or changes it; `DELETE` takes it away with its grants |
| `GET /api/v1/bots/{id}/grants` | token | Rust-only: `{grants: [{tool, createdAt}]}`: what the bot may use without asking |
| `DELETE /api/v1/bots/{id}/grants/{tool}` | token | Rust-only: has it ask again |
| `GET /api/v1/bots/{id}/memories`, `POST` | token | Rust-only: `{memories: [{id, text, createdAt, updatedAt}]}`, oldest first; `POST` takes `{text}` → 201 `{memory}` |
| `PATCH /api/v1/bots/{id}/memories/{memoryId}`, `DELETE` | token | Rust-only: `{text}` → `{memory}`; `DELETE` forgets it |
| `POST /api/v1/bots/{id}/tasks/{taskId}/stop` | token | Rust-only: stops a task for good; the bot is not told |

### When a message was sent

Claude Code tells its agent the date, not the time, and the daemon can be in
another country than the user. So a plain chat's agent gets a note with each
message: `Sent: Friday 2026-12-25 14:32 (Europe/Stockholm, UTC+01:00). Region:
sv-SE.` The app sends its timezone and region with the message; a scheduled
message uses its schedule's timezone, and one without a timezone the daemon's
own clock. The note is not part of the message or stored with it: it goes
to the driver as `_meta.orc.context` on `session/prompt`, which gives it to
Claude Code through a `UserPromptSubmit` hook. Coding chats get none.

### Attached files

A message can carry files of any type. Each is uploaded first and waits in
`<data>/attachments/staged/<file id>/`; the message that names it moves it to
`<data>/attachments/<session id>/<file id>/<name>`, outside the worktree so it
never shows up in git. The agent is told the paths after the message's text
and reads what it needs, so a large file does not fill its context. Claude Code
is started with `--add-dir` for the chat's folder (`_meta.orc.filesDir`), so
reading there does not ask. In a plain chat a `PreToolUse` hook refuses every
Read outside that folder, whatever the user's Claude Code settings allow. Other agents follow their own rules for files
outside the worktree.

Word, Excel, PowerPoint, OpenDocument and zip files, which agents cannot read as
they are, also get their text in `<file id>/as-text/<name>.txt` (5 MB at most).
Names are cleaned to what every system accepts. A chat's files are removed when
it ends; an upload no message used is removed after a day. Refused: empty files
(`INVALID_ATTACHMENT_DATA`), too large ones (`ATTACHMENT_TOO_LARGE`), and ids
that are unknown or already sent (400 `ATTACHMENT_NOT_FOUND`).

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
projects (`asWorkspace`) and per-project `config`.

### Cloning a project

A daemon on another machine gets its projects by cloning, as the Go daemon
does (`service/project/clone.go`), with its routes, shapes and error codes:

- The clone goes to `<destinationParent>/<repository name>`. Unlike the Go
  daemon, `destinationParent` may be left out: the clone then goes to
  `<ORC_HOME>/repos`. A filesystem root, the home folder, its Desktop,
  Documents and Downloads, and the rest of `ORC_HOME` are refused
  (`PROJECT_SETUP_PATH_UNSAFE`); an existing destination is a 409
  (`CLONE_DESTINATION_EXISTS`).
- URLs may be HTTPS, SSH (`ssh://` or `user@host:path`), `git://` or
  `file://`. A URL carrying credentials (an HTTPS user or token, any
  password, a query) is refused (`GIT_URL_CONTAINS_CREDENTIALS`): private
  repositories use the daemon machine's own Git credentials, an SSH key or a
  credential helper. Git never prompts (`GIT_TERMINAL_PROMPT=0`).
- git clones into a hidden `.orc-clone-<id>` folder beside the destination,
  renamed into place only when it succeeds. A network failure is retried
  twice (`retrying` progress, then `GIT_CLONE_NETWORK_FAILED`, 503); others
  are `GIT_CLONE_FAILED`. git's own output is never returned, since it can
  contain a URL with secrets.
- The clone belongs to its request: when the client disconnects, git's whole
  process tree is ended and the staging folder removed.
- A prepared clone carries `.git/.orc-clone-prepared` with its
  `preparationId`. Only that id registers it (`POST /projects` with
  `clonePreparationId`; otherwise 409 `CLONE_PREPARATION_MISMATCH`) or
  cleans it up; registering removes the marker. `POST /projects/clone`
  does both steps and removes the checkout if registering fails, or if the
  repository has no commits (`CLONE_EMPTY_REPOSITORY`).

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

**Launching Claude Code.** The daemon runs its own driver, `orcd claude-acp`
(`crates/orc-claude`), one per chat: it speaks ACP to the daemon and drives
Claude Code directly through its headless protocol (`claude -p --input-format
stream-json --output-format stream-json`, with the Agent SDKs' stdio control
messages). No Node runtime and no adapter are involved. It drives your own
Claude Code (`CLAUDE_CODE_EXECUTABLE`): `ORC_CLAUDE_EXECUTABLE`, else
`claude` on `PATH`, else `~/.local/bin/claude`. It uses your Claude login;
the daemon stores none. `ORC_CLAUDE_ACP_COMMAND` runs any other program as
the agent instead (the scripted one below).

**Launching OpenCode.** A chat created with `"harness": "opencode"` runs
your own `opencode acp` (`ORC_OPENCODE_EXECUTABLE`, else `opencode` on
`PATH`, else `~/.opencode/bin/opencode`), which speaks ACP itself. OpenCode's
session modes are its agents, so the launch adds four primary agents to
`OPENCODE_CONFIG_CONTENT` (merged over yours): `orc-default`,
`orc-accept-edits`, `orc-auto` and `orc-bypass` (the only one with a rule,
`permission: "allow"`). The daemon answers the others' requests as the Go
driver did: in accept-edits it allows edits once, in auto everything OpenCode
asks about, so your deny rules still hold. Usage limits stay Claude Code's.

**Launching Cursor and Grok.** `"harness": "cursor"` runs your own
`cursor-agent acp` (`ORC_CURSOR_EXECUTABLE`, else `cursor-agent` on `PATH`,
else where its installer puts it) and `"harness": "grok"` your own `grok agent
stdio` (`ORC_GROK_EXECUTABLE`, else `grok` on `PATH`, else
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
  `session_info_update` `_meta["orc/compaction"]` (started, completed with the
  tokens it freed, failed), not reply text; `_ao/session/background_tasks`,
  `background_task_output`, `stop_background_task` and `can_hibernate`.

Not carried over: steering (`_session/steering`) and the session-failure
extension (retry details), which the Rust daemon does not use. The driver is
the only way a chat runs Claude Code: orc no longer uses or ships the Node
adapter.

To try the UI without spending tokens, point the daemon at the scripted agent:

```bash
cd rust && cargo build
ORC_CLAUDE_ACP_COMMAND="$PWD/target/debug/fake-acp-agent" npm start --prefix desktop
```

The same binary plays OpenCode, Cursor and Grok when run as they are (`opencode
acp`, `cursor-agent acp`, `grok agent stdio`): point
`ORC_OPENCODE_EXECUTABLE`, `ORC_CURSOR_EXECUTABLE` or `ORC_GROK_EXECUTABLE`
at `$PWD/target/debug/fake-acp-agent`. A prompt containing "flags" answers
with how it was launched.

Or keep the real driver and script Claude Code itself:

```bash
ORC_CLAUDE_EXECUTABLE="$PWD/target/debug/fake-claude" npm start --prefix desktop
```

It replays stream-json scenarios (`crates/orcd/fake-claude/scenarios`) by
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

**Questions** (Claude Code's `AskUserQuestion`, our driver only) arrive as a
permission request whose `_meta.orc.questions` holds the questions (each with
`question`, `header`, `options` of `label`/`description`, `multiSelect`). The
approval's `detail.questions` carries them, and they are never answered for the
user, whatever the mode. Resolve with the allow option (`answer`) and
`answers`, question text → the chosen label or the user's own words (a list
for a multi-select); every question needs one (`CHAT_ANSWERS_REQUIRED`,
`CHAT_ANSWERS_INVALID`). The reject option (`skip`) needs none. The answers go
back in the outcome's `_meta.orc.answers`, reach Claude Code as the tool's
`updatedInput.answers`, and are kept in the approval's `detail.answers`.

**Events** are the Go ones: `session_created` (`{id, sessionId, projectId}`)
and `session_updated` (`{id, sessionId, conversationId, activity,
isTerminated}`) for every change to a chat or its conversation. Streamed text
is written as it arrives but announced at most every 100 ms; an open chat
refetches its snapshot on each event (coalesced to one request at a time).

Error codes as in Go: `PROJECT_ID_REQUIRED`, `PROJECT_NOT_FOUND`,
`UNKNOWN_HARNESS`, `SESSION_NOT_FOUND`, `SESSION_TERMINATED`,
`CHAT_MESSAGE_EMPTY`, `CHAT_NO_ACTIVE_TURN`, `CHAT_DECISION_REQUIRED`,
`CHAT_DECISION_NOT_OFFERED`, `CHAT_REQUEST_NOT_PENDING`,
`CHAT_DRIVER_UNAVAILABLE` (the agent is not running), `TOO_MANY_ATTACHMENTS`,
`UNSUPPORTED_ATTACHMENT_TYPE`, `INVALID_ATTACHMENT_DATA`, `ATTACHMENT_TOO_LARGE`;
plus Rust-only `ATTACHMENT_NOT_FOUND`,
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
steering, editing and branching turns; conversation paging;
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

### Slash commands and skills

Agents report the slash commands they accept, skills and custom commands
included, in ACP `available_commands_update`, and run one when a prompt
starts with `/name`. The daemon stores each chat's latest list and when it
was reported (migrations 8, 9 and 11) and serves it in the Go shape,
`{skills: [{name, displayName, description, inputHint?, source: "agent"}]}`,
plus, Rust-only, `fromOtherProject`:

- `GET /api/v1/sessions/{id}/conversation/skills`: the chat's list; before
  its agent has reported one, what the same agent last reported in the
  chat's project, else in any project (then `fromOtherProject: true`, and
  the menu says some may not apply: project skills differ).
- `GET /api/v1/agents/{agent}/skills?projectId=` (for a new chat): the same
  fallback.

There is no endpoint to run one: the composer offers the list when a
message starts with `/`, and the text goes to the agent as typed, except
that a leading command typed in another case (`/Review`) is sent as the
chat's agent lists it (`/review`), from the chat's own list or one reported
in the same project. Agents match command names exactly. Claude
Code's commands that only work in its terminal are left out of the list
(`orc-claude`).

Go's approval modes map to Claude Code's `default`, `acceptEdits`, `auto`,
`bypassPermissions` and `plan`; its `dontAsk` has no Go name and is not
offered. For OpenCode they map to the `orc-*` agents above and its own `plan`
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

## Bots

A bot is a lasting assistant with a name, a role and instructions of its own.
It is one session (id `bot-<n>`, `workspace.kind` `bot`, `projectId` `""`) that
does not end by itself, in the folder `<data>/bots/<id>`. Its messages,
attachments and model go through `/sessions/{id}/...` like any chat's, but
`GET /sessions` leaves bots and their tasks out, and what makes no sense for one
(ending, archiving, approval modes) is refused with `BOT_SESSION`.

An agent answers one message at a time, so a bot hands longer work to **tasks**
and stays free to talk. A task is a second session (id `task-<n>`,
`workspace.kind` `bot_task`) in the bot's folder:

- The bot starts, checks, messages and stops tasks with tools on orc's own MCP
  server (`start_task`, `check_task`, `message_task`, `stop_task`), at most
  three at once. The user can read and stop a task, not write to it
  (`BOT_TASK`).
- When a task's agent has nothing more to do, its last words are the result. It
  goes to the bot as a message with `origin` `task`
  (`<task_result task="…" title="…" status="…">`), which the bot answers in its
  chat. A failed task is told the same way; a stopped one is not.
- A task cut off by a daemon restart is taken up again, three times at most. A
  result the bot had not finished answering is sent to it again, as often.

**Routines** are schedules of a bot's: `POST /schedules` with `kind` `bot` and the
bot as `sessionId`. They follow the rules under [Schedules](#schedules), but each
run is a task (its `routineId` is the schedule, and the run's `sessionId` the
task), so only what came of it reaches the bot's chat. A run is told what the
last one answered, to tell what is new. It is skipped while the previous run
works or while the bot has three tasks running; one that runs only once waits
instead, for 6 hours at most. A routine has no model, agent or
approval mode of its own, and goes when its bot does.

A bot makes, lists, changes and deletes its own routines with tools
(`create_routine` and so on, `orc-daemon/src/bot_routines.rs`): at most 20 of
them, and none that runs more often than every 15 minutes.

**Memory** is short notes (500 characters each, 6,000 in all) that stand at the
end of the bot's instructions, for it and its tasks. The bot keeps them with
`remember` and `forget`, and the user reads and changes them in the bot's
details. Its agent reads its instructions only when it starts, so a change by
the user starts it again, between turns. A full memory answers `MEMORY_FULL`.

Bots run Claude Code only, with web search, web fetch and its file tools
(`Read`, `Write`, `Edit`, `Glob`, `Grep`) and no terminal. A `PreToolUse` hook
(`orc-claude/src/fence.rs`) keeps the file tools in the bot's folder; files the
user attached can be read. Whatever else of Claude Code's own asks is refused, never put to the user.

**Plugins** (`orc-daemon/src/plugins`) are sets of tools the user gives one bot. Each
is an MCP server of its agents', named by the plugin's id and answered by the
daemon. A tool that only reads runs at once (`_meta.orc.allowedTools` tells the
driver which do); any other **asks first**, whatever the user's Claude Code settings
allow. So does opening a web page once a bot has or had a plugin (`_meta.orc.guardPages`),
since what it read could be in the address: only pages the user wrote the address of, or that a web search found, open
unasked, and "always" is for that one site (`orc-claude/src/web.rs`). The request says in words what it would do, with the whole text it would
send (`detail.preview`). What is always allowed of a plugin is forgotten when it is moved
to another account or server.

- **GitHub** uses the `gh` login of the daemon's computer, on github.com only. It can be
  limited to some repositories, which the daemon checks on every call.
- **Forgejo** (and Gitea) uses a server's address and an access token made there, with the
  same tools and limit. The settings are tried on the server before they are saved.
- **Calendar** is a CalDAV account (user name and app password), optionally kept to some
  of its calendars. An event is changed or deleted by its id with its title and start: what
  the user was shown, so the daemon refuses if they are not the event's. Events that repeat
  or have guests can only be read.
- **Calendar link** reads calendars through their secret iCal links, for Google Calendar
  and Outlook, which take no password over CalDAV.
- **Email** reads over IMAP, never marking a mail as read, and sends over SMTP, with an app
  password. The servers of the large providers are known. A mail is moved by its number with
  its subject, compared as for the calendar. Connections are encrypted, save to a server on
  the daemon's own computer.
- **Servers** runs the `ssh` of the daemon's computer, with the keys and names set up there,
  on the servers the user lists. Status and logs are read with fixed commands. Any other
  command asks every time: a plugin can say that a tool cannot be allowed for good.

A plugin's tokens are kept in orc's database, which only the user can read on Linux and
macOS, and are not encrypted. The API never answers them (a field with `secret`); saving a
plugin with one left empty keeps it, unless the server's address changed. Requests with a
token follow no redirects.

A task's open questions are in its `approvals` (activities, answered at
`/sessions/{taskId}/conversation/approvals/…`), and the bot's `waitingTasks` counts
the tasks that have any; the app shows them in the bot's chat. "Always allow" is
remembered for that bot and its tasks (`GET /bots/{id}/grants`) until it is taken back.

Changes are on the event stream as `bot_created`, `bot_updated` and
`bot_deleted`, with `projectId` `""` and the bot's id as `sessionId`.

## Schedules

A schedule sends a prompt on its own: on a five-field cron expression
(`minute hour day month weekday`, read in its IANA `timezone`, `UTC` by
default, so `0 9 * * 1-5` is 09:00 local on weekdays across DST), or once at
`runAt`. Without `sessionId` each run starts a new chat in the project, named
after the schedule, with the schedule's agent, model, approval mode and plan
mode; with `sessionId` the prompt is sent to that chat, queueing behind
anything it is doing. A schedule without a `name` is named after the
prompt's first line.

With `kind: "chat"` (and no `projectId`) a schedule is for plain chats: each
run starts a plain chat on the daemon's computer (as `POST /sessions` with
`kind: "chat"` does), or with `sessionId` sends to a plain chat. It has no
approval or plan mode and runs Claude Code only (`INVALID_PERMISSION_MODE`,
`HARNESS_NOT_SUPPORTED`); its `sessionId` must be a plain chat, and a project's
schedule cannot target one (`SESSION_PROJECT_MISMATCH`). Every schedule's view
has `kind`: `chat`, `code` or `bot` (a bot's [routine](#bots)); a plain-chat schedule's `projectId` is `""`.

The daemon runs them, so they fire with no desktop connected. It sleeps until
the earliest `nextRunAt` (a minute at most) and wakes early when a schedule
changes. Rules:

- The next run is recorded before the prompt goes out, so a crash cannot send
  the same run twice. Every run, skipped or not, is a `runs` row: `started`
  (with the chat's `sessionId`), `skipped` or `failed` (with a `note`).
- Missed runs (the daemon was down) are not replayed: a schedule fires once, for
  the latest time it missed, then follows its timetable. If that time is more
  than 6 hours ago the run is skipped.
- A new-chat schedule skips a run while the chat from its previous run is
  still starting, working or waiting for an approval. Unattended runs stop at
  approval prompts, so give a schedule an approval mode such as `auto` when
  nobody will be there to answer.
- A schedule that sends to a chat skips its runs while that chat is archived or
  marked done, and resumes when the chat is reopened. `POST
  /schedules/{id}/run` still sends, which reopens the chat like any message.
- A one-off turns off once it has run or been skipped; changing its `runAt` (or
  giving it a `cron`) turns it back on. A schedule whose chat has ended turns
  off at its next run; removing a project deletes its schedules.

Changes are on the event stream as `schedule_created`, `schedule_updated`
(`{schedule}`), `schedule_deleted` (`{scheduleId}`) and `schedule_run`
(`{scheduleId, run}`). Error codes: `PROJECT_ID_REQUIRED`,
`SCHEDULE_PROMPT_REQUIRED`, `SCHEDULE_PROMPT_TOO_LONG` (a routine's), `SCHEDULE_NAME_REQUIRED`, `SCHEDULE_NAME_TOO_LONG`,
`SCHEDULE_TRIGGER_REQUIRED` (neither or both of `cron` and `runAt`),
`INVALID_CRON`, `INVALID_TIMEZONE`, `RUN_AT_IN_PAST`, `UNKNOWN_HARNESS`,
`INVALID_PERMISSION_MODE`, `PROJECT_NOT_FOUND`, `SESSION_NOT_FOUND`,
`SESSION_PROJECT_MISMATCH`, `SESSION_TERMINATED`, `SCHEDULE_NOT_FOUND`,
`KIND_NOT_SUPPORTED`, `HARNESS_NOT_SUPPORTED`.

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
modified or untracked files were left (a submodule's own changes count too).
The removal runs after `DELETE` has answered, since build output can take
minutes to delete; `workspace.state` stays `ready` until it is done, and a
`session_updated` event follows. An ended chat still `ready` at start-up (the
daemon stopped mid-removal, or it failed) is tried again. The branch is
deleted only when it still points at `diffBaseSha`; commits on it stay, and
the note is then "The branch was kept". The slim app shows the branch beside
the chat title, and after a chat ends it says whether the worktree was removed
or kept, with an Open folder button when the folder is still there. A worktree
that cannot be created leaves the chat exited, with the git error in
`provisionError` and `workspace.note`, and the spawn answers
`WORKTREE_CREATE_FAILED`.

## Pull requests

A chat has any number of pull requests attached; the desktop lists them at the
top of the details rail's Changes view, with their state, checks, review,
conflicts and size. orc only reads from the code host.

- **Automatic**: a refresh looks in every remote of the chat's repository for
  pull requests from the chat's branch, or from the branch its worktree has
  checked out now. The base branch and the remotes' default branches do not
  count, nor do forks that are not one of the remotes. A closed or merged one
  must have been opened after the chat started, since branch names are used
  again.
- **By hand**: any other one, by its link or number. A bare `#12` is looked for
  in `origin` first, then in the other remotes.
- **By the agent**: a coding chat's agent has the tools `attach_pull_request`,
  `detach_pull_request` and `list_attached_pull_requests` for its own chat, for
  one it opened from another branch or when it is asked to. The daemon names an
  MCP server, `orcd mcp`, when it opens the session; it carries the calls to
  the daemon (`POST /agent-tools/mcp`). Claude Code runs them without asking.
- **Detached** ones stay detached: only attaching one (by hand or by the agent)
  brings it back.

Hosts are asked only while the Changes view shows (when it opens, after the
agent's steps, on window focus and every minute; at most every 15 seconds).
Nothing polls in the background, and a merged pull request is not read again.
What was last read is stored, so it still shows when the host is unreachable.

GitHub (`github.com`) is the only host so far. It is read through the
[GitHub CLI](https://cli.github.com) with the login of the user `orcd` runs as
(`gh auth login`), so a server needs `gh` too; orc stores no token. Another
host is one implementation of the `Forge` trait
(`crates/orc-daemon/src/forge`), listed in `forge::all`; the database, API and
desktop do not change.

`prs` has the Go daemon's `SessionPRSummary` shape. orc does not read all of
it: `labels`, `requestedReviewers`, `commits`, `review.unresolvedBy` and
`mergeability.reasons` are always empty, `commitCount` is 0, and
`review.hasUnresolvedHumanComments` and `ci.autoInjectCI` are false.

## Running it

Requires a stable Rust toolchain (1.89 or newer) and Node 24 or newer.

```bash
cd rust
cargo build
cargo test --workspace

./target/debug/orcd serve            # foreground, http://127.0.0.1:3301
./target/debug/orcd status           # exit 0 running, 3 not running
```

### On a server

`orcd` can run on another machine (a home server, say) and be reached over
the network. It speaks plain HTTP, so listening anywhere but loopback takes
an explicit opt-in; on an untrusted network put a VPN or a TLS reverse proxy
in front of it. The easiest way is the Docker image,
`ghcr.io/alexemilberg/orc:<version>`, published with every release: see
[docker/README.md](docker/README.md).

```bash
orcd token create laptop             # prints a device token, once; one per computer
ORC_LISTEN=0.0.0.0:3301 ORC_ALLOW_INSECURE_HTTP=1 orcd serve
orcd token list                      # name, created, last used (never the token)
orcd token revoke laptop             # its next request is refused
```

Each computer sends its own device token as `Authorization: Bearer <token>`.
`orcd token` opens the database directly, so it works whether the daemon is
running or not, and a new or revoked token takes effect on the next request
(an event stream already open keeps running until it reconnects).

**Connecting the desktop app.** The app can be connected to several daemons
at once: this computer's own and any number of servers. Settings → Servers →
Add a server takes the address (`http://192.168.1.50:3301`, or `https://…`
behind a reverse proxy) and this computer's device token for it; a server is
saved and connected to only once it answers with the token. Each daemon has a
switch: turning one off stops using it (this computer's daemon stops, with its
chats) and hides its projects until it is back on. Edit takes a new address
or token, Remove forgets the server.

Each project lives on one daemon, and its chats run there: Add project asks
which daemon to put it on (when more than one is up), and a new chat goes to
its project's daemon. With several daemons the sidebar lists each one's
projects under its name, with its status, and Cmd+K and the new-chat picker
name the daemon beside the project. The renderer names projects and chats by
`<daemonId>:<id>` (`local`, `env` or the saved server's id), because two
daemons can both have a project `orc`; every request goes to that daemon with
its own id. For each server:

- The token stays in the main process, as the local daemon's does; it is
  saved in `connection.json` under the app's profile, encrypted with the OS
  keychain (Electron `safeStorage`), or owner-only where none is available.
- `/healthz` is polled every 10 seconds. A server that stops answering shows
  as "Server not reachable" and the app reconnects by itself; a refused token
  says so and waits for a new one. A server on another minor version than
  the app gets a warning on the home page.
- Its chats have no "Open in" or "Open folder": those folders are on the
  server.
- Adding a project to it offers Clone a repository (on the server, with git's
  progress and Cancel) and Open a folder, which browses the server's folders
  (`GET /api/v1/fs/dirs`) instead of this computer's.

`ORC_REMOTE_URL` (with `ORC_REMOTE_TOKEN`) connects to just that server for
one run, without touching the saved choices; Settings cannot change them then.
A `connection.json` from before several daemons reads as the one daemon it
had chosen.

**Notifications.** While no orc window is focused, the desktop app shows a
system notification when a chat asks for approval or has a question, and when
its work finishes or fails (not when you interrupt it). Clicking one opens the
chat; one that no longer holds (answered, working again) or whose chat you have
opened since is taken back. It
covers every connected daemon, for as long as the app runs (also in the tray). Settings →
Notifications switches each kind off. A bot's notification is its reply; its
tasks show none, since the bot tells what came of them. `desktop/src/main/chat-notifier.ts`
decides, from the change stream.

The desktop app starts its own daemon from `rust/target/debug` (or
`target/release`) on a free port:

```bash
cd rust/desktop
npm ci
npm start
```

A development run's window, taskbar and tray icons say DEV in red, to tell it from
an installed orc. After changing `assets/icon.*`, remake them on Windows with
`scripts/make-dev-icons.ps1`.

Rust binaries do not live in `src/bin/` (the old app's root `.gitignore`
ignored every `bin/` folder): they are explicit `[[bin]]` targets elsewhere
(e.g. `crates/orcd/fake-agent/main.rs`).

Checks mirrored in CI (`.github/workflows/rust.yml`):

```bash
cd rust && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cd rust/desktop && npm run typecheck && npm test && npm run build:renderer
```

Test chat behaviour against `fake-acp-agent`: it needs no login and costs no
tokens, and the end-to-end tests and the db-flow tool (below) use it. A check
with the real Claude Code spends the user's tokens: keep it to one short
prompt that uses no tools, in a throwaway `ORC_HOME` and repository.

To look at the renderer without Electron, run `npx vite --config
vite.renderer.config.ts` in `rust/desktop` and open it with
`?daemon=ready`, `?daemon=starting` or `?daemon=failed` (add `&projects=0` for the
first-run state): in a plain browser
during development it uses a fake bridge with an in-memory daemon.

To see what the daemon writes to its database, and when, through one chat's
life, run `node rust/tools/db-flow/run.mjs`. It records a real run with the
fake agent and writes `rust/target/db-flow/database-flow.html`; see
[tools/db-flow](tools/db-flow/README.md).

## Releases

The port has its own version, separate from the fork's desktop app: the cargo
workspace version in `Cargo.toml` (and its crates in `Cargo.lock`) and
`desktop/package.json` (and its lock file) must agree, which CI checks.
Releases are GitHub Releases tagged `orc-v<version>`, never `v<version>`, and
are never marked "Latest", so they stay out of the fork's in-app updater.

Releases are automatic and come from the commit messages, which follow
[Conventional Commits](https://www.conventionalcommits.org/). On every push to
main, `.github/workflows/release-please.yml` runs
[release-please](https://github.com/googleapis/release-please) (configured in
`release-please-config.json`; the last released version is in
`.release-please-manifest.json`) over the commits under `rust/` since the last
release:

- `fix:` (and `perf:`) bumps the patch version: 0.4.1 → 0.4.2.
- `feat:` bumps the minor version: 0.4.1 → 0.5.0. Before 1.0 a breaking change
  (`feat!:`, or a `BREAKING CHANGE:` footer) does too.
- `refactor:`, `docs:`, `test:`, `ci:`, `chore:` and the like release nothing
  on their own and stay out of the changelog.

When there is something to release, it opens a pull request,
`chore(rust): release orc <version>`, that bumps the version and adds the
changes to `CHANGELOG.md`, checks the version files agree, and merges it
straight away. Label that pull request `autorelease: hold` to keep it open (it
then collects later changes) and merge it by hand when you want. To pick the
version, add a `Release-As: 1.0.0` footer to a commit. Do not bump the version
by hand in a feature PR: release-please would then propose the same version
again.

```bash
node rust/tools/release/version.mjs              # print the version
node rust/tools/release/version.mjs check        # what CI runs
```

Once the `Rust port` workflow passes on the merged version bump,
`.github/workflows/rust-release.yml` builds the version if `orc-v<version>` does
not exist yet and publishes it; a push that changes no version releases
nothing. It can also be run by hand from the Actions tab for any ref whose
version has no release. The release notes are the version's `CHANGELOG.md`
section (or GitHub's generated notes when it has none), and the workflow then
labels the release pull request `autorelease: tagged`, without which
release-please opens no next one.

All this needs a `RELEASE_PLEASE_TOKEN` secret: a fine-grained token for this
repository with read and write access to contents and pull requests. GitHub's
own token may not open pull requests here, and a merge made with it would not
start the `Rust port` workflow, so no release would follow.

**Windows x64:** an unsigned NSIS installer,
`orc-<version>-windows-x64-setup.exe` (`desktop/makers/maker-nsis.ts`, a slim
copy of the old app's `frontend/makers/maker-nsis.ts`). It installs per user,
by default into `%LOCALAPPDATA%\Programs\orc`, with shortcuts and an
uninstaller; app state stays in `~/.orc`. The packaged app carries the
release `orcd.exe` in its resources folder (`desktop/scripts/prepare-package.mjs`
builds it); it is also the Claude Code driver, so no Node runtime or ACP
adapter ships. Only Chromium's `en-US` locale ships. Claude Code itself is not bundled.

**Linux x64:** an unsigned AppImage, `orc-<version>-linux-x86_64.AppImage`
(`desktop/makers/maker-appimage.ts`), built on Ubuntu 22.04 so it runs on that
glibc or newer. It is one self-contained executable: `chmod +x` it and run it,
nothing to install. It carries the release `orcd` the same way and needs FUSE 2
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
to keep a fixed path for launchers. Its cache lives in `~/.orc/updater`. Only builds with
`ORC_RELEASE_REPO` baked in update (the release workflow sets it); local and
development builds do not.

orc moved to [alexemilberg/orc](https://github.com/alexemilberg/orc). The last release from this
repository, 0.39.1, is 0.39.0 with that repository baked in instead of this one,
so an installed orc goes on to the releases made there.

## Where state lives

Everything is under `~/.orc`. Earlier builds kept it in `~/.ao/rust`, which
has the same layout: when that exists and `~/.orc` does not, the desktop app
runs `orcd move-home` on start-up. It renames the folder to `~/.orc`, points
the databases' chats at their moved worktrees, runs `git worktree repair` in
each, and renames Claude Code's transcript folders to match, so chats resume.
It refuses while a daemon holds either home's lock, and the app then quits
saying so. An `aors.db` left in a home is renamed to `orc.db` when the daemon
starts.

| Path | Contents |
| --- | --- |
| `~/.orc/running.json` | `{pid, port, host, startedAt, version, token}`; owner-only on Unix |
| `~/.orc/orc.lock` | Single-instance lock, held by the OS while the daemon runs |
| `~/.orc/data/orc.db` | The SQLite database (WAL mode): projects, chats and their conversations; schema version in `PRAGMA user_version`. A database from a newer `orcd` is refused, not downgraded |
| `~/.orc/data/worktrees/` | Per-chat git worktrees, `<project id>/<session id>` |
| `~/.orc/data/attachments/` | Files attached to messages, `<session id>/<file id>/<name>`, and uploads waiting for one in `staged/` |
| `~/.orc/logs/daemon.log` | Daemon stderr, when started by the desktop app |
| `~/.orc/electron/` | The packaged desktop app's Electron profile, with `connection.json`: whether this computer's daemon runs, and the saved servers (each switched on or off, with its token encrypted), and `notifications.json`: what it notifies about |
| `~/.orc/updater/` | The packaged app's updater: downloaded updates and its `app-update.yml` |
| `~/.orc/dev/` | Development desktop runs: their own daemon home and Electron profile (`dev/electron`) |

| Variable | Default | Effect |
| --- | --- | --- |
| `ORC_HOME` | `~/.orc` (desktop dev: `~/.orc/dev`) | Moves all daemon state; must be absolute |
| `ORC_PORT` | `3301` | `orcd serve` port; `0` picks a free one |
| `ORC_LISTEN` | `127.0.0.1` | `orcd serve` address: an IP (`0.0.0.0`, `::`, `192.168.1.50`) or IP and port (`0.0.0.0:3301`, whose port wins over `ORC_PORT`) |
| `ORC_ALLOW_INSECURE_HTTP` | unset | Set to `1` to let `orcd serve` listen on a non-loopback address over plain HTTP; refused without it |
| `ORC_TOKEN` | random per start | Bearer token for `serve`, at least 32 characters; read from the environment so it never appears on a command line |
| `ORC_BIN` | cargo build output | Desktop app: the `orcd` binary to run |
| `ORC_REMOTE_URL`, `ORC_REMOTE_TOKEN` | unset | Desktop app: use only the `orcd` at this address with this device token for this run, instead of the saved daemons |
| `ORC_DEV_ELECTRON_DIR` | `~/.orc/dev/electron` | Desktop app, development only: the Electron profile |
| `ORC_CLAUDE_ACP_COMMAND` | unset | Run this program as the chat agent instead of Claude Code (e.g. `fake-acp-agent`) |
| `ORC_CLAUDE_EXECUTABLE` | `claude` on `PATH`, then `~/.local/bin/claude` | The Claude Code the driver drives |
| `ORC_OPENCODE_EXECUTABLE` | `opencode` on `PATH`, then `~/.opencode/bin/opencode` | The OpenCode that OpenCode chats run (`opencode acp`) |
| `ORC_CURSOR_EXECUTABLE` | `cursor-agent` on `PATH`, then its installer's location | The Cursor Agent that Cursor chats run (`cursor-agent acp`) |
| `ORC_GROK_EXECUTABLE` | `grok` on `PATH`, then `~/.grok/bin/grok` | The Grok Build that Grok chats run (`grok agent stdio`) |
| `ORC_CLAUDE_TRACE` | unset | `orcd claude-acp`: append every line Claude Code writes to this file (debugging, recording scenarios) |
| `RUST_LOG` | `info` | Daemon log filter |


## Security model

- The daemon binds `127.0.0.1` unless `ORC_LISTEN` says otherwise, and any
  non-loopback address also needs `ORC_ALLOW_INSECURE_HTTP=1`: the daemon
  speaks plain HTTP, so whoever exposes it says so explicitly.
- Every `/api/v1` request needs `Authorization: Bearer <token>`; that
  includes unknown routes, so route names do not leak. The token is either
  the daemon's own (minted per start, compared in constant time, kept only in
  the run file) or a device token from `orcd token create`: `orc_` and 256
  random bits, of which only a SHA-256 is stored, looked up by that hash.
  Anyone holding a valid token can have agents run commands on the daemon's
  machine; revoke a lost computer's token with `orcd token revoke`.
- Agents never get the daemon's token: with it they could answer their own
  permission prompts. orc's tools for them have a separate key, which opens
  only `/agent-tools/mcp` and acts only on that agent's chat. It ends with the
  daemon.
- A request with an `Origin` header is refused (403), token or not: browser
  pages cannot reach the API (no CSRF, no DNS rebinding).
- The renderer has no token and never calls the daemon. It asks the main
  process over IPC (`window.orc`); the main process accepts only its own
  window, checks the method and that the path is a plain `/api/v1/...` path
  (no dot segments, encoded slashes or absolute URLs), and adds the token.
- The window is sandboxed with context isolation, blocks navigation and
  pop-ups, and built pages carry a strict Content-Security-Policy.

## Process lifecycle

**Closing the window.** Settings → General says what closing the main window
does: keep running in the tray (the default), quit, or ask each time. Linux
quits by default, as some desktops show no tray and the app cannot tell. In
the tray the window is only hidden, so the daemon, its chats and its schedules
carry on; the tray icon's menu opens orc, starts a chat, installs a downloaded
update or quits, and starting orc again brings the window back. Chats in
windows of their own just close. Set to quit, orc quits with its last window
on screen. Quitting asks first when chats on this computer are running (a
server's run on without the app). The rules are in
`desktop/src/main/window-close.ts`; the choice is kept in `window.json` in the
app's `userData`.

The desktop app spawns `orcd serve --port 0 --exit-on-stdin-close`, hands it a
fresh token in `ORC_TOKEN`, and waits for one JSON line on stdout:
`{"event":"ready","pid":…,"port":…,"version":"…"}`. On quit it closes the
daemon's stdin, and the daemon drains requests and removes its run file
(killed after 3 seconds if it does not stop). If the app dies without
quitting, the daemon still stops: on Unix its stdin reaches end-of-file; on
Windows, Node puts children in a job object that ends them with the app. A
daemon ended that way leaves its run file behind: `orcd status` reports it as
stale, and the next start replaces it. The single-instance lock is released by
the OS either way.

**Agent processes.** Each chat's agent (`orcd claude-acp`, and
the Claude Code and tools it starts) runs as one unit:

- Windows: inside a job object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`,
  started suspended so every descendant joins it. Ending the chat ends the
  whole tree, and so does the daemon ending in any way, a crash included:
  the OS closes the job handle.
- Unix: as a process-group leader; ending the chat signals the group. If the
  daemon is killed, the agent sees its stdin close and exits; processes the
  agent started may outlive it there (not yet handled).

On Windows, Defender scans each freshly built `orcd.exe` the first time it
runs, which can delay that one start by up to about 20 seconds. Later starts
take milliseconds.
