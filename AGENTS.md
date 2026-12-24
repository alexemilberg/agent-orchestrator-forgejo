# AGENTS.md

## Repo layout

- `rust/`: the product. A Cargo workspace (`rust/crates/*`: `orcd` binary,
  `orc-daemon`, `orc-acp`, `orc-claude`, `orc-store`) and the orc desktop app (`rust/desktop`,
  Electron + React + shadcn primitives). `rust/README.md` is the reference for
  phases, API, chat, worktrees, releases, state and process lifecycle.
- `legacy/agent-orchestrator`: the old Go + Electron app, a submodule pinned
  for reference. Read it for inspiration; never edit it or move its pin as part
  of feature work. Fetch it with `git submodule update --init legacy/agent-orchestrator`.
- `DESIGN.md`: the UI design standard.

## Commands

Rust (from `rust/`):

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

Desktop (from `rust/desktop/`, Node 24; run a real `npm ci` in a fresh worktree):

```bash
npm ci
npm run typecheck
npm test                    # vitest: src/**/*.test.ts and scripts/**/*.test.mjs
npm run build:renderer
node ../tools/release/version.mjs check
npm start                   # run orc against a locally built orcd
```

CI is `.github/workflows/rust.yml` (daemon on Ubuntu and Windows, desktop on
Ubuntu; its `ci` check sums them up and reports on every pull request);
`.github/workflows/rust-release.yml` builds and releases orc.

## Coding conventions and hard rules

- **State lives under `~/.orc` only.** The daemon keeps everything under
  `~/.orc` (`ORC_HOME`), never an OS-default app-data location. The desktop
  app pins Electron's `userData` under `~/.orc`; do not remove that override.
- **API compatibility.** Endpoints use the old Go daemon's paths and JSON
  shapes (`legacy/agent-orchestrator/backend/internal/httpd/apispec/openapi.yaml`),
  including the error envelope, but orc's own names: the event stream's
  header is `X-Orc-Event-After`. Endpoints that exist only here are listed in
  `rust/README.md`.
- **Use the scripted agent for tests and demos.** `fake-acp-agent`
  (`ORC_CLAUDE_ACP_COMMAND`) costs nothing, and so does `fake-claude`
  (`ORC_CLAUDE_EXECUTABLE`) for our own driver; a check against real Claude Code
  spends the user's tokens, so keep it to one tiny no-tools prompt.
- **UI work follows `DESIGN.md`.** Build from the shadcn primitives in
  `rust/desktop/src/renderer/components/ui`; tokens are in
  `rust/desktop/src/renderer/tokens.css`.
- **Claude Code is driven by `orcd claude-acp`** (`rust/crates/orc-claude`), our
  own ACP agent over Claude Code's stream-json protocol; no Node adapter ships.
  Test it with `fake-claude`, whose scenarios are recorded-shape stream-json.
- One PR per feature; conventional commit messages. They decide orc's next
  version (`feat` minor, `fix`/`perf` patch, see
  [Releases](rust/README.md#releases)), so pick the type a user would see, and
  do not bump the version by hand in a feature PR.
