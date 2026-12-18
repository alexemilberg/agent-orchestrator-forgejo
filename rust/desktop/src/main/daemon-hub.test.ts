import { describe, expect, it } from "vitest";
import type { DaemonState } from "../shared/bridge";
import { DaemonHub, type DaemonBackend } from "./daemon-hub";

class FakeBackend implements DaemonBackend {
	state: DaemonState = { phase: "starting" };
	stopped = false;
	constructor(
		readonly name: string,
		readonly report: (state: DaemonState) => void,
	) {}
	getState() {
		return this.state;
	}
	connection() {
		return this.state.phase === "ready" ? { baseUrl: `http://${this.name}`, token: "t" } : null;
	}
	start() {}
	async stop() {
		this.stopped = true;
	}
	async restart() {}
	async request() {
		return { status: 200, ok: true, body: this.name };
	}
	ready() {
		this.state = { phase: "ready", pid: 1, port: 1, version: "0", home: "/", address: this.name };
		this.report(this.state);
	}
}

describe("DaemonHub", () => {
	it("switches backends, stopping the old one and ignoring its late reports", async () => {
		const seen: { phase: string; source: string | null }[] = [];
		const hub = new DaemonHub((state, ready) => seen.push({ phase: state.phase, source: ready?.source ?? null }));
		let local!: FakeBackend;
		await hub.use((report) => (local = new FakeBackend("local", report)), "local");
		local.ready();
		expect(hub.isRemote()).toBe(false);
		expect(hub.connection()).toEqual({ baseUrl: "http://local", token: "t", source: "local" });

		let remote!: FakeBackend;
		await hub.use((report) => (remote = new FakeBackend("srv", report)), "http://srv");
		expect(local.stopped).toBe(true);
		expect(hub.isRemote()).toBe(true);
		const before = seen.length;
		local.ready(); // a late report from the replaced backend
		expect(seen.length).toBe(before);
		remote.ready();
		expect(seen.at(-1)).toEqual({ phase: "ready", source: "http://srv" });
		expect((await hub.request({ method: "GET", path: "/api/v1/x" })).body).toBe("srv");
	});
});
