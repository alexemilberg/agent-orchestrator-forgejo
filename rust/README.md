# Rust port (experimental)

A from-scratch port of the Agent Orchestrator daemon to Rust, plus a slim
Electron app to drive it. It grows in small phases; each one ends with
something that runs. It lives beside the Go backend and does not replace it:
`backend/` and `frontend/` are untouched, and upstream syncs never conflict
with this folder.

| Path | What it is |
| --- | --- |
| `crates/ao-daemon` | The daemon library: state paths, run file, single-instance lock, token guard, HTTP routes, projects, the change stream |
| `crates/ao-store` | SQLite storage: versioned migrations, projects, the `change_log` and its live broadcast |
| `crates/aors` | The `aors` binary: `serve`, `status`, `version` |
| `desktop/` | Slim Electron + React supervisor (shadcn primitives, the main app's design tokens) |

Crates for ACP and chat are added in the phase that needs them.

## Phases

- [x] **0. Scaffold.** `aors serve` on loopback with health probes, a
  token-guarded `/api/v1`, a run file and single-instance locking; the desktop
  app starts and supervises the daemon and shows its status.
- [x] **1. Projects.** `GET/POST /api/v1/projects`, `GET/DELETE
  /api/v1/projects/{id}`; SQLite with a `change_log` table and the SSE stream
  `GET /api/v1/events`; a project sidebar with add (native folder picker) and
  remove, kept current by the change stream.
- [ ] **2. Chat with Claude Code over ACP.** Sessions run `claude-agent-acp`
  (the adapter pinned in `frontend/acp-runtime`) in the project folder;
  conversation snapshot, send, interrupt, approvals; the chat timeline and
  composer.
- [ ] **3. Durability.** Sessions survive a daemon restart and resume through
  ACP `session/load`; kill and archive; process-tree cleanup.
- [ ] **4. Worktrees.** A git worktree and branch per session.

Later, roughly in order: Codex (app-server protocol), model and permission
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
| `GET /api/v1/events` | token | SSE change stream: `?after=<seq>\|latest`, `Last-Event-ID`, `cursor` and `heartbeat` frames, `X-AO-Event-After` |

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

Checks mirrored in CI (`.github/workflows/rust.yml`):

```bash
cd rust && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cd rust/desktop && npm run typecheck && npm test && npm run build:renderer
```

To look at the renderer without Electron, run `npx vite --config
vite.renderer.config.ts` in `rust/desktop` and open it with
`?daemon=ready`, `?daemon=starting` or `?daemon=failed` (add `&projects=0` for the
first-run state): in a plain browser
during development it uses a fake bridge with an in-memory daemon.

## Where state lives

Everything is under `~/.ao/rust`, separate from the Go daemon's `~/.ao/data`
and `~/.ao/running.json`, so both can run side by side (the Go daemon on 3001,
this one on 3301).

| Path | Contents |
| --- | --- |
| `~/.ao/rust/running.json` | `{pid, port, startedAt, version, token}`; owner-only on Unix |
| `~/.ao/rust/aors.lock` | Single-instance lock, held by the OS while the daemon runs |
| `~/.ao/rust/data/aors.db` | The SQLite database (WAL mode); schema version in `PRAGMA user_version`. A database from a newer `aors` is refused, not downgraded |
| `~/.ao/rust/logs/daemon.log` | Daemon stderr, when started by the desktop app |
| `~/.ao/rust/electron/` | The packaged desktop app's Electron profile |
| `~/.ao/rust/dev/` | Development desktop runs: their own daemon home and Electron profile (`dev/electron`) |

| Variable | Default | Effect |
| --- | --- | --- |
| `AORS_HOME` | `~/.ao/rust` (desktop dev: `~/.ao/rust/dev`) | Moves all daemon state; must be absolute |
| `AORS_PORT` | `3301` | `aors serve` port; `0` picks a free one |
| `AORS_TOKEN` | random per start | Bearer token for `serve`, at least 32 characters; read from the environment so it never appears on a command line |
| `AORS_BIN` | cargo build output | Desktop app: the `aors` binary to run |
| `AORS_DEV_ELECTRON_DIR` | `~/.ao/rust/dev/electron` | Desktop app, development only: the Electron profile |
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

On Windows, Defender scans each freshly built `aors.exe` the first time it
runs, which can delay that one start by up to about 20 seconds. Later starts
take milliseconds.
