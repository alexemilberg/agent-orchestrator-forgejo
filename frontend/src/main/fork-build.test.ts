// @vitest-environment node
// forgejo: fork builds keep their state under ~/.ao/forgejo (fork-build.ts).
import { readFileSync } from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { applyForkStateDefaults, FORK_DAEMON_PORT, forkStateRoot, isForkBuild } from "./fork-build";

const home = path.join(path.sep, "home", "u");
const root = path.join(home, ".ao", "forgejo");

describe("fork build state", () => {
	afterEach(() => vi.unstubAllEnvs());

	it("reads AO_FORK_BUILD", () => {
		vi.stubEnv("AO_FORK_BUILD", "1");
		expect(isForkBuild()).toBe(true);
		vi.stubEnv("AO_FORK_BUILD", "");
		expect(isForkBuild()).toBe(false);
	});

	it("keeps the state root under ~/.ao", () => {
		expect(forkStateRoot(home)).toBe(root);
	});

	it("points data, run file and port at the fork's own state", () => {
		const env: NodeJS.ProcessEnv = {};
		applyForkStateDefaults(env, home);
		expect(env).toEqual({
			AO_DATA_DIR: path.join(root, "data"),
			AO_RUN_FILE: path.join(root, "running.json"),
			AO_PORT: String(FORK_DAEMON_PORT),
		});
		// Upstream's daemon uses 3001 and its dev build 3002.
		expect(FORK_DAEMON_PORT).not.toBe(3001);
		expect(FORK_DAEMON_PORT).not.toBe(3002);
	});

	it("is applied by main.ts's first import, before main.ts reads AO_DATA_DIR at load", () => {
		const source = readFileSync(path.join(import.meta.dirname, "..", "main.ts"), "utf8");
		const firstImport = source.split(/\r?\n/).find((line) => line.startsWith("import "));
		expect(firstImport).toMatch(/^import "\.\/main\/fork-state";/);
	});

	it("keeps explicit overrides and fills blank ones", () => {
		const env: NodeJS.ProcessEnv = { AO_DATA_DIR: "/custom/data", AO_RUN_FILE: "  ", AO_PORT: "4000" };
		applyForkStateDefaults(env, home);
		expect(env.AO_DATA_DIR).toBe("/custom/data");
		expect(env.AO_RUN_FILE).toBe(path.join(root, "running.json"));
		expect(env.AO_PORT).toBe("4000");
	});
});
