import path from "node:path";
import { describe, expect, it } from "vitest";
import {
	LineTail,
	isAllowedApiPath,
	parseReadyLine,
	resolveDaemonBinary,
	resolveDaemonHome,
	resolveUserDataDir,
	validateDaemonRequest,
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
