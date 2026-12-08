# CLAUDE.md

Read and follow [`AGENTS.md`](AGENTS.md) for repository layout, commands,
coding conventions, and hard rules. The product is the Rust port in `rust/`;
`legacy/agent-orchestrator` is the old app, kept read-only for reference.

## App state lives under `~/.ao` only

All of orc's state, the `aors` daemon's home (`~/.ao/rust`, overridable via
`AORS_HOME`), its run file, worktrees, and the Electron app's `userData`
(Chromium cache, cookies, local/session storage, crash dumps), must resolve
under `~/.ao`. Never write state to `~/Library/Application Support`,
`%APPDATA%` or any other OS-default app-data location. `rust/desktop/src/main.ts`
pins Electron's `userData` under `~/.ao`; do not remove that override.

## Design system

Read [`DESIGN.md`](DESIGN.md) before making any visual or UI decision. Its
reference files are in the old app (`legacy/agent-orchestrator`, fetch it with
`git submodule update --init legacy/agent-orchestrator`). Build new UI from the
shadcn primitives in `rust/desktop/src/renderer/components/ui` where a
component fits.
