// Pure helpers for supervising `aors`: no Electron, no child processes, so
// they are unit-tested directly.

import path from "node:path";
import type { DaemonRequest, HttpMethod } from "../shared/bridge";

export interface ReadyLine {
	pid: number;
	port: number;
	version: string;
}

/** Parses the `{"event":"ready",...}` line `aors serve` prints on stdout. */
export function parseReadyLine(line: string): ReadyLine | null {
	let value: unknown;
	try {
		value = JSON.parse(line.trim());
	} catch {
		return null;
	}
	if (typeof value !== "object" || value === null) return null;
	const v = value as Record<string, unknown>;
	if (v.event !== "ready") return null;
	if (!Number.isInteger(v.pid) || !Number.isInteger(v.port)) return null;
	const port = v.port as number;
	if (port <= 0 || port > 65535) return null;
	return { pid: v.pid as number, port, version: typeof v.version === "string" ? v.version : "unknown" };
}

export function daemonBinaryName(platform: NodeJS.Platform): string {
	return platform === "win32" ? "aors.exe" : "aors";
}

export interface BinaryLookup {
	env: Record<string, string | undefined>;
	platform: NodeJS.Platform;
	isPackaged: boolean;
	/** `app.getAppPath()`: rust/desktop in development. */
	appPath: string;
	/** `process.resourcesPath` in a packaged app. */
	resourcesPath: string;
	exists: (file: string) => boolean;
}

/**
 * Where to find `aors`, most explicit first: `AORS_BIN`, then the packaged
 * resources folder, then the workspace's cargo build output (debug before
 * release, so a fresh `cargo build` wins).
 */
export function resolveDaemonBinary(lookup: BinaryLookup): { path: string } | { error: string } {
	const name = daemonBinaryName(lookup.platform);
	const explicit = lookup.env.AORS_BIN?.trim();
	if (explicit) {
		return lookup.exists(explicit) ? { path: explicit } : { error: `AORS_BIN points at ${explicit}, which does not exist` };
	}
	const candidates = lookup.isPackaged
		? [path.join(lookup.resourcesPath, name)]
		: [
				path.join(lookup.appPath, "..", "target", "debug", name),
				path.join(lookup.appPath, "..", "target", "release", name),
			];
	const found = candidates.find((c) => lookup.exists(c));
	if (found) return { path: found };
	return {
		error: lookup.isPackaged
			? `The bundled daemon is missing (${candidates[0]}).`
			: `No aors build found. Run \`cargo build\` in rust/, or set AORS_BIN. Looked in: ${candidates.join(", ")}`,
	};
}

/**
 * The daemon home for this app. Development runs get their own home under
 * the same root, so `npm start` never collides with a daemon started by hand
 * on the default `~/.ao/rust`. `AORS_HOME` overrides both.
 */
export function resolveDaemonHome(env: Record<string, string | undefined>, homedir: string, isPackaged: boolean): string {
	const explicit = env.AORS_HOME?.trim();
	if (explicit) return explicit;
	const root = path.join(homedir, ".ao", "rust");
	return isPackaged ? root : path.join(root, "dev");
}

/** Electron's `userData` (Chromium profile), pinned under `~/.ao` per CLAUDE.md. */
export function resolveUserDataDir(env: Record<string, string | undefined>, homedir: string, isPackaged: boolean): string {
	const root = path.join(homedir, ".ao", "rust");
	if (isPackaged) return path.join(root, "electron");
	return env.AORS_DEV_ELECTRON_DIR?.trim() || path.join(root, "dev", "electron");
}

const METHODS: ReadonlySet<HttpMethod> = new Set(["GET", "POST", "PUT", "PATCH", "DELETE"]);

/**
 * Validates a request from the renderer before the main process forwards it
 * with the token. Only `/api/v1/...` paths on the daemon itself: no absolute
 * URLs, no dot segments, no backslashes.
 */
export function validateDaemonRequest(req: unknown): { ok: true; req: DaemonRequest } | { ok: false; reason: string } {
	if (typeof req !== "object" || req === null) return { ok: false, reason: "request must be an object" };
	const r = req as Record<string, unknown>;
	if (typeof r.method !== "string" || !METHODS.has(r.method as HttpMethod)) {
		return { ok: false, reason: "unsupported method" };
	}
	if (typeof r.path !== "string" || !isAllowedApiPath(r.path)) {
		return { ok: false, reason: "path must be a daemon /api/v1/ path" };
	}
	return { ok: true, req: { method: r.method as HttpMethod, path: r.path, body: r.body } };
}

export function isAllowedApiPath(p: string): boolean {
	if (!p.startsWith("/api/v1/")) return false;
	if (p.includes("\\") || p.includes("://")) return false;
	const pathname = p.split(/[?#]/, 1)[0];
	return !pathname.split("/").some((seg) => seg === "." || seg === ".." || /%2e/i.test(seg) || /%2f/i.test(seg));
}

/** Keeps the last `max` lines of a stream, for showing why a daemon failed. */
export class LineTail {
	private lines: string[] = [];
	private partial = "";

	constructor(private readonly max: number) {}

	push(chunk: string): void {
		const parts = (this.partial + chunk).split(/\r?\n/);
		this.partial = parts.pop() ?? "";
		for (const line of parts) {
			if (line.length === 0) continue;
			this.lines.push(line);
			if (this.lines.length > this.max) this.lines.shift();
		}
	}

	text(): string {
		return [...this.lines, ...(this.partial ? [this.partial] : [])].slice(-this.max).join("\n");
	}
}
