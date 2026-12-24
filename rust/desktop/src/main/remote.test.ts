import { afterEach, describe, expect, it, vi } from "vitest";
import type { DaemonState } from "../shared/bridge";
import { normalizeServerUrl, probeServer, RemoteDaemon, sendDaemonRequest, urlAddress, urlPort, versionsMatch } from "./remote";

describe("normalizeServerUrl", () => {
	it("accepts http and https, adds http:// to a bare host, drops the trailing slash", () => {
		expect(normalizeServerUrl(" 192.168.1.50:3301 ")).toEqual({ ok: true, url: "http://192.168.1.50:3301" });
		expect(normalizeServerUrl("https://orc.example.com/")).toEqual({ ok: true, url: "https://orc.example.com" });
		expect(normalizeServerUrl("https://example.com/orc/")).toEqual({ ok: true, url: "https://example.com/orc" });
		expect(normalizeServerUrl("http://[::1]:3301")).toEqual({ ok: true, url: "http://[::1]:3301" });
	});

	it("refuses other schemes, credentials, queries and empty input", () => {
		for (const bad of ["", "ftp://x", "http://u:p@host", "http://host/?a=1", "http://host/#x", "http://"]) {
			expect(normalizeServerUrl(bad).ok, bad).toBe(false);
		}
	});
});

describe("url helpers", () => {
	it("reads the port, defaulting by scheme", () => {
		expect(urlPort("http://h:3301")).toBe(3301);
		expect(urlPort("http://h")).toBe(80);
		expect(urlPort("https://h/orc")).toBe(443);
		expect(urlAddress("https://h/orc")).toBe("h:443/orc");
		expect(urlAddress("http://192.168.1.50:3301")).toBe("192.168.1.50:3301");
	});
});

describe("versionsMatch", () => {
	it("compares major and minor only", () => {
		expect(versionsMatch("0.17.0", "0.17.3")).toBe(true);
		expect(versionsMatch("0.17.0", "0.18.0")).toBe(false);
		expect(versionsMatch("1.2.0", "2.2.0")).toBe(false);
		expect(versionsMatch("0.17.0", "unknown")).toBe(true);
	});
});

/** A fetch that answers from a table of `path → [status, body]`. */
function fakeFetch(routes: Record<string, [number, unknown] | Error>, seen: { url: string; init?: RequestInit }[] = []): typeof fetch {
	return (async (input: string | URL | Request, init?: RequestInit) => {
		const url = String(input);
		seen.push({ url, init });
		const path = new URL(url).pathname;
		const route = routes[path];
		if (!route) throw new Error(`ECONNREFUSED ${url}`);
		if (route instanceof Error) throw route;
		const [status, body] = route;
		return new Response(body === undefined ? "" : JSON.stringify(body), { status });
	}) as typeof fetch;
}

const ORC = { "/healthz": [200, { status: "ok", service: "orcd", pid: 7 }] as [number, unknown] };

describe("sendDaemonRequest", () => {
	it("adds the token and JSON body, and parses the answer", async () => {
		const seen: { url: string; init?: RequestInit }[] = [];
		const res = await sendDaemonRequest("http://h:1/pre", "tok", { method: "POST", path: "/api/v1/projects", body: { a: 1 } }, fakeFetch({ "/pre/api/v1/projects": [201, { ok: 1 }] }, seen));
		expect(res).toEqual({ status: 201, ok: true, body: { ok: 1 } });
		expect(seen[0].url).toBe("http://h:1/pre/api/v1/projects");
		const headers = seen[0].init?.headers as Record<string, string>;
		expect(headers.Authorization).toBe("Bearer tok");
		expect(seen[0].init?.body).toBe('{"a":1}');
	});

	it("sends bytes as they are", async () => {
		const seen: { url: string; init?: RequestInit }[] = [];
		const body = new Uint8Array([1, 2, 3]);
		await sendDaemonRequest("http://h:1", "tok", { method: "POST", path: "/api/v1/attachments", body }, fakeFetch({ "/api/v1/attachments": [201, {}] }, seen));
		expect((seen[0].init?.headers as Record<string, string>)["Content-Type"]).toBe("application/octet-stream");
		expect(seen[0].init?.body).toBe(body);
	});

	it("reports an unreachable daemon as 502", async () => {
		const res = await sendDaemonRequest("http://h:1", "t", { method: "GET", path: "/api/v1/daemon" }, fakeFetch({}));
		expect(res.status).toBe(502);
		expect((res.body as { code: string }).code).toBe("DAEMON_UNREACHABLE");
	});
});

describe("probeServer", () => {
	it("reads the daemon's version with a good token", async () => {
		const result = await probeServer("http://h:1", "t", fakeFetch({ ...ORC, "/api/v1/daemon": [200, { version: "0.17.0", pid: 7, home: "/data" }] }));
		expect(result).toEqual({ ok: true, info: { version: "0.17.0", pid: 7, home: "/data" } });
	});

	it("tells an unreachable server, a refused token and something else apart", async () => {
		expect(await probeServer("http://h:1", "t", fakeFetch({}))).toMatchObject({ ok: false, reason: "unreachable" });
		expect(await probeServer("http://h:1", "t", fakeFetch({ ...ORC, "/api/v1/daemon": [401, { code: "UNAUTHORIZED" }] }))).toMatchObject({
			ok: false,
			reason: "unauthorized",
		});
		expect(await probeServer("http://h:1", "t", fakeFetch({ "/healthz": [200, { service: "nginx" }] }))).toMatchObject({ ok: false, reason: "not_orc" });
	});
});

describe("RemoteDaemon", () => {
	afterEach(() => vi.useRealTimers());

	async function settle(states: DaemonState[], phase: DaemonState["phase"]) {
		for (let i = 0; i < 50 && states.at(-1)?.phase !== phase; i++) await vi.advanceTimersByTimeAsync(100);
		return states.at(-1);
	}

	it("connects, reports a version mismatch, and forwards requests with the token", async () => {
		vi.useFakeTimers();
		const states: DaemonState[] = [];
		const seen: { url: string; init?: RequestInit }[] = [];
		const remote = new RemoteDaemon({
			url: "http://srv:3301",
			token: "orc_x",
			appVersion: "0.18.0",
			onState: (s) => states.push(s),
			fetchImpl: fakeFetch({ ...ORC, "/api/v1/daemon": [200, { version: "0.17.0", pid: 7, home: "/data" }], "/api/v1/projects": [200, { projects: [] }] }, seen),
		});
		remote.start();
		const ready = await settle(states, "ready");
		expect(ready).toMatchObject({
			phase: "ready",
			pid: 7,
			port: 3301,
			address: "srv:3301",
			remote: { url: "http://srv:3301" },
			versionMismatch: { app: "0.18.0", daemon: "0.17.0" },
		});
		expect(remote.connection()).toEqual({ baseUrl: "http://srv:3301", token: "orc_x" });
		const res = await remote.request({ method: "GET", path: "/api/v1/projects" });
		expect(res.ok).toBe(true);
		await remote.stop();
	});

	it("does not retry a refused token", async () => {
		vi.useFakeTimers();
		const states: DaemonState[] = [];
		const seen: { url: string }[] = [];
		const remote = new RemoteDaemon({
			url: "http://srv:3301",
			token: "bad",
			appVersion: "0.17.0",
			onState: (s) => states.push(s),
			fetchImpl: fakeFetch({ ...ORC, "/api/v1/daemon": [401, {}] }, seen),
		});
		remote.start();
		expect(await settle(states, "failed")).toMatchObject({ phase: "failed", reason: "unauthorized" });
		const calls = seen.length;
		await vi.advanceTimersByTimeAsync(60_000);
		expect(seen.length).toBe(calls);
		await remote.stop();
	});

	it("reconnects to a server that comes back", async () => {
		vi.useFakeTimers();
		const states: DaemonState[] = [];
		const routes: Record<string, [number, unknown] | Error> = {};
		const remote = new RemoteDaemon({ url: "http://srv:3301", token: "t", appVersion: "0.17.0", onState: (s) => states.push(s), fetchImpl: fakeFetch(routes) });
		remote.start();
		expect(await settle(states, "failed")).toMatchObject({ phase: "failed", reason: "unreachable" });
		Object.assign(routes, ORC, { "/api/v1/daemon": [200, { version: "0.17.0", pid: 7, home: "/data" }] });
		await vi.advanceTimersByTimeAsync(20_000);
		expect(states.at(-1)?.phase).toBe("ready");

		// It goes away: the health poll notices.
		for (const key of Object.keys(routes)) delete routes[key];
		await vi.advanceTimersByTimeAsync(11_000);
		expect(states.some((s, i) => i > 0 && s.phase === "failed" && s.message.startsWith("Lost the connection"))).toBe(true);
		await remote.stop();
	});
});
