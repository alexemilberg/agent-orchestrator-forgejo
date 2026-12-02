// forgejo: fork desktop builds and how they stay apart from upstream's app.
//
// .github/workflows/fork-release.yml builds with AO_FORK_BUILD=1, which
// vite.main.config.ts bakes into the main bundle (forge.config.ts reads it from
// the build environment). A fork build:
//
// - updates from the fork's own GitHub Releases (the build bakes the fork into
//   app-update.yml and the release publishes the latest*.yml feeds);
// - ignores upstream's desktop version floor, which would otherwise call a
//   fork build unsupported and send the user to upstream's downloads;
// - installs and runs as its own app next to upstream's Orchestrator: its own
//   Windows app id, name and install folder (forge.config.ts), and its own
//   state under ~/.ao/forgejo (Electron profile, daemon data, run file, port),
//   so it never touches upstream's ~/.ao data. A fork build is usually newer
//   than the installed upstream app, and its database migrations would leave
//   that app unable to open shared data.

import path from "node:path";

export const FORK_APP_ID = "dev.agent-orchestrator.forgejo";
export const FORK_DISPLAY_NAME = "Orchestrator Forgejo";
// Upstream's daemon uses 3001 and its dev build 3002.
export const FORK_DAEMON_PORT = 3003;

export function isForkBuild(): boolean {
	return process.env.AO_FORK_BUILD === "1";
}

/** The fork build's state root, still under ~/.ao as AO requires. */
export function forkStateRoot(homeDir: string): string {
	return path.join(homeDir, ".ao", "forgejo");
}

/**
 * Point a fork build's daemon state at ~/.ao/forgejo. Mirrors the dev build's
 * ~/.ao/dev isolation through the overrides AO already honors (AO_DATA_DIR,
 * AO_RUN_FILE, AO_PORT); an explicit value in the environment still wins.
 */
export function applyForkStateDefaults(env: NodeJS.ProcessEnv, homeDir: string): void {
	const root = forkStateRoot(homeDir);
	const defaults: Record<string, string> = {
		AO_DATA_DIR: path.join(root, "data"),
		AO_RUN_FILE: path.join(root, "running.json"),
		AO_PORT: String(FORK_DAEMON_PORT),
	};
	for (const [key, value] of Object.entries(defaults)) {
		if (!env[key]?.trim()) env[key] = value;
	}
}
