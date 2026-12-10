# orc: Agent Orchestrator in Rust

orc is a desktop app for supervising AI coding agents: projects, chats with
Claude Code over the Agent Client Protocol, a git worktree per chat. It is a
from-scratch Rust port of [Agent Orchestrator](https://github.com/OrchestratorInc/agent-orchestrator):
the `orcd` daemon (Rust) and a slim Electron + React app that drives it.

Everything lives in [`rust/`](rust/); [`rust/README.md`](rust/README.md) covers
the phases, the API, running it, releases and where state lives.

| Path | What it is |
| --- | --- |
| `rust/crates` | The `orcd` daemon and its libraries (ACP client, SQLite store) |
| `rust/desktop` | orc, the Electron + React desktop app |
| `rust/tools` | Release versioning and the db-flow dev tool |
| `legacy/agent-orchestrator` | The old Go + Electron app, for reference only (a submodule, see below) |
| `DESIGN.md` | The design standard the desktop UI follows |

## Getting started

```bash
cd rust
cargo build                              # the orcd daemon
npm ci --prefix desktop && npm start --prefix desktop
```

Releases are Windows zips published as `orc-v<version>` GitHub releases (see
[Releases](rust/README.md#releases)).

## The old app (`legacy/agent-orchestrator`)

This repository started as a fork of OrchestratorInc/agent-orchestrator with
Forgejo/Gitea support added. That Go backend and Electron app are no longer
developed here. They were removed from `main` and are kept as a submodule
pinned to `5d2708674c`, the last `main` commit that still contained them, so
they can be read for inspiration. It is not fetched by default:

```bash
git submodule update --init legacy/agent-orchestrator   # shallow: just that commit
git submodule deinit legacy/agent-orchestrator          # drop the checkout again
```

Treat it as read-only. Upstream changes are no longer merged into `main`; the
`upstream-main` branch still mirrors upstream for reference.

## License

Apache-2.0, see [LICENSE](LICENSE).
