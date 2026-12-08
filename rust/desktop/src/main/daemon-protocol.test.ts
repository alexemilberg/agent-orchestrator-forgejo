import path from "node:path";
import { describe, expect, it } from "vitest";
import {
	SseParser,
	daemonExtraEnv,
	reconnectDelay,
	LineTail,
	isAllowedApiPath,
	parseReadyLine,
	resolveDaemonBinary,
	resolveDaemonHome,
	resolveUserDataDir,
	validateDaemonRequest,
	validateOpenPath,
	validateClipboardText,
	MAX_CLIPBOARD_CHARS,
	type BinaryLookup,
} from "./daemon-protocol";

describe("parseReadyLine", () => {
	it("reads the ready event", () => {
		expect(parseReadyLine('{"event":"ready","pid":12,"port":4321,"version":"0.1.0"}\n')).toEqual({
			pid: 12,
			port: 4321,
			version: "0.1.0",
		});
	});

	it("ignores other lines", () => {
		expect(parseReadyLine("not json")).toBeNull();
		expect(parseReadyLine('{"event":"log"}')).toBeNull();
		expect(parseReadyLine("null")).toBeNull();
		expect(parseReadyLine('{"event":"ready","pid":"12","port":4321}')).toBeNull();
	});

	it("rejects impossible ports", () => {
		expect(parseReadyLine('{"event":"ready","pid":1,"port":0}')).toBeNull();
		expect(parseReadyLine('{"event":"ready","pid":1,"port":70000}')).toBeNull();
	});
});

describe("resolveDaemonBinary", () => {
	const appPath = path.join("/repo", "rust", "desktop");
	const base: BinaryLookup = {
		env: {},
		platform: "linux",
		isPackaged: false,
		appPath,
		resourcesPath: "/opt/app/resources",
		exists: () => false,
	};
	const debug = path.join(appPath, "..", "target", "debug", "aors");
	const release = path.join(appPath, "..", "target", "release", "aors");

	it("prefers AORS_BIN", () => {
		expect(resolveDaemonBinary({ ...base, env: { AORS_BIN: "/x/aors" }, exists: () => true })).toEqual({ path: "/x/aors" });
	});

	it("reports a missing AORS_BIN instead of falling back", () => {
		const result = resolveDaemonBinary({ ...base, env: { AORS_BIN: "/x/aors" }, exists: (f) => f === debug });
		expect(result).toHaveProperty("error");
	});

	it("uses the debug build before the release build in development", () => {
		expect(resolveDaemonBinary({ ...base, exists: () => true })).toEqual({ path: debug });
		expect(resolveDaemonBinary({ ...base, exists: (f) => f === release })).toEqual({ path: release });
	});

	it("adds .exe on Windows", () => {
		const exe = path.join(appPath, "..", "target", "debug", "aors.exe");
		expect(resolveDaemonBinary({ ...base, platform: "win32", exists: (f) => f === exe })).toEqual({ path: exe });
	});

	it("uses the resources folder when packaged", () => {
		const bundled = path.join("/opt/app/resources", "aors");
		expect(resolveDaemonBinary({ ...base, isPackaged: true, exists: (f) => f === bundled })).toEqual({ path: bundled });
	});

	it("explains how to build when nothing is found", () => {
		const result = resolveDaemonBinary(base);
		expect("error" in result && result.error).toMatch(/cargo build/);
	});
});

describe("daemonExtraEnv", () => {
	const resourcesPath = path.join("/opt", "orc", "resources");
	const runtime = path.join(resourcesPath, "acp-runtime");
	const execPath = path.join("/opt", "orc", "orc.exe");
	const packaged = { env: {}, isPackaged: true, resourcesPath, execPath, exists: (f: string) => f === runtime };

	it("points a packaged daemon at the bundled adapter, run on the app's own Node", () => {
		expect(daemonExtraEnv(packaged)).toEqual({ AORS_ACP_RUNTIME_DIR: runtime, AORS_ACP_NODE: execPath });
	});

	it("keeps the user's own Node", () => {
		expect(daemonExtraEnv({ ...packaged, env: { AORS_ACP_NODE: "/my/node" } })).toEqual({ AORS_ACP_RUNTIME_DIR: runtime });
	});

	it("leaves the user's own runtime or agent command alone", () => {
		expect(daemonExtraEnv({ ...packaged, env: { AORS_ACP_RUNTIME_DIR: "/mine" } })).toEqual({});
		expect(daemonExtraEnv({ ...packaged, env: { AORS_CLAUDE_ACP_COMMAND: "/fake" } })).toEqual({});
	});

	it("adds nothing in development or without a bundled runtime", () => {
		expect(daemonExtraEnv({ ...packaged, isPackaged: false })).toEqual({});
		expect(daemonExtraEnv({ ...packaged, exists: () => false })).toEqual({});
	});
});

describe("state locations", () => {
	const home = path.join("/home", "me");

	it("keeps the daemon home under ~/.ao/rust, with a separate dev home", () => {
		expect(resolveDaemonHome({}, home, true)).toBe(path.join(home, ".ao", "rust"));
		expect(resolveDaemonHome({}, home, false)).toBe(path.join(home, ".ao", "rust", "dev"));
		expect(resolveDaemonHome({ AORS_HOME: "/elsewhere" }, home, true)).toBe("/elsewhere");
	});

	it("pins Electron userData under ~/.ao/rust", () => {
		expect(resolveUserDataDir({}, home, true)).toBe(path.join(home, ".ao", "rust", "electron"));
		expect(resolveUserDataDir({}, home, false)).toBe(path.join(home, ".ao", "rust", "dev", "electron"));
		expect(resolveUserDataDir({ AORS_DEV_ELECTRON_DIR: "/tmp/e" }, home, false)).toBe("/tmp/e");
		// Packaged builds are not overridable.
		expect(resolveUserDataDir({ AORS_DEV_ELECTRON_DIR: "/tmp/e" }, home, true)).toBe(path.join(home, ".ao", "rust", "electron"));
	});
});

describe("isAllowedApiPath", () => {
	it.each(["/api/v1/daemon", "/api/v1/projects/p1", "/api/v1/projects?x=1"])("allows %s", (p) => {
		expect(isAllowedApiPath(p)).toBe(true);
	});

	it.each([
		"/healthz",
		"api/v1/daemon",
		"/api/v2/x",
		"/api/v1/../shutdown",
		"/api/v1/./x",
		"/api/v1/%2e%2e/x",
		"/api/v1/a%2Fb",
		"/api/v1/http://evil",
		"/api/v1\\x",
	])("refuses %s", (p) => {
		expect(isAllowedApiPath(p)).toBe(false);
	});
});

describe("validateDaemonRequest", () => {
	it("accepts a well-formed request", () => {
		expect(validateDaemonRequest({ method: "POST", path: "/api/v1/projects", body: { a: 1 } })).toEqual({
			ok: true,
			req: { method: "POST", path: "/api/v1/projects", body: { a: 1 } },
		});
	});

	it("rejects bad methods and paths", () => {
		expect(validateDaemonRequest({ method: "TRACE", path: "/api/v1/x" }).ok).toBe(false);
		expect(validateDaemonRequest({ method: "GET", path: "/healthz" }).ok).toBe(false);
		expect(validateDaemonRequest(null).ok).toBe(false);
		expect(validateDaemonRequest("GET /api/v1/x").ok).toBe(false);
	});
});

describe("validateOpenPath", () => {
	it("accepts an absolute path", () => {
		const abs = path.resolve("worktrees");
		expect(validateOpenPath(abs)).toEqual({ ok: true, path: abs });
	});

	it("rejects a relative, empty, or broken path", () => {
		expect(validateOpenPath("worktrees").ok).toBe(false);
		expect(validateOpenPath("").ok).toBe(false);
		expect(validateOpenPath("  ").ok).toBe(false);
		expect(validateOpenPath(path.resolve("a") + "\0").ok).toBe(false);
		expect(validateOpenPath(12).ok).toBe(false);
	});
});

describe("validateClipboardText", () => {
	it("accepts any string, including empty and multi-line", () => {
		expect(validateClipboardText("")).toEqual({ ok: true, text: "" });
		expect(validateClipboardText("a\r\nb")).toEqual({ ok: true, text: "a\r\nb" });
	});

	it("rejects non-strings and oversized text", () => {
		expect(validateClipboardText(12).ok).toBe(false);
		expect(validateClipboardText(null).ok).toBe(false);
		expect(validateClipboardText("x".repeat(MAX_CLIPBOARD_CHARS + 1)).ok).toBe(false);
	});
});

describe("LineTail", () => {
	it("keeps the last lines across chunk boundaries", () => {
		const tail = new LineTail(2);
		tail.push("one\ntw");
		tail.push("o\r\nthree\n");
		tail.push("fou");
		expect(tail.text()).toBe("three\nfou");
	});

	it("skips blank lines", () => {
		const tail = new LineTail(5);
		tail.push("\n\na\n\n");
		expect(tail.text()).toBe("a");
	});
});

describe("SseParser", () => {
	it("parses frames split across chunks", () => {
		const p = new SseParser();
		expect(p.push("id: 1\nevent: project_cre")).toEqual([]);
		expect(p.push('ated\ndata: {"seq":1}\n')).toEqual([]);
		expect(p.push("\n")).toEqual([{ id: "1", event: "project_created", data: '{"seq":1}' }]);
	});

	it("handles CRLF, comments, multi-line data and back-to-back frames", () => {
		const p = new SseParser();
		const frames = p.push(": hello\r\nevent: heartbeat\r\ndata: {}\r\n\r\ndata: a\ndata: b\n\nid: 7\nevent: cursor\ndata: {}\n\n");
		expect(frames).toEqual([
			{ event: "heartbeat", data: "{}" },
			{ data: "a\nb" },
			{ id: "7", event: "cursor", data: "{}" },
		]);
	});

	it("ignores blank lines between frames", () => {
		expect(new SseParser().push("\n\n\n")).toEqual([]);
	});
});

describe("reconnectDelay", () => {
	it("backs off and caps", () => {
		expect(reconnectDelay(0)).toBe(500);
		expect(reconnectDelay(1)).toBe(1000);
		expect(reconnectDelay(3)).toBe(4000);
		expect(reconnectDelay(10)).toBe(5000);
	});
});
