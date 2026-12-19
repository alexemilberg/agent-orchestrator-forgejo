import { describe, expect, it } from "vitest";
import type { DaemonInfo, DaemonState } from "../shared/bridge";
import { DaemonHub, type DaemonBackend, type DaemonSpec, type HubListener } from "./daemon-hub";

class FakeBackend implements DaemonBackend {
	state: DaemonState = { phase: "starting" };
	started = false;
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
	start() {
		this.started = true;
	}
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

function recorder() {
	const states: { id: string; phase: string; ready: boolean }[] = [];
	const removed: string[] = [];
	let list: DaemonInfo[] = [];
	const listener: HubListener = {
		onState: (id, state, ready) => states.push({ id, phase: state.phase, ready: ready !== null }),
		onRemoved: (id) => removed.push(id),
		onList: (next) => (list = next),
	};
	return { states, removed, listener, list: () => list };
}

describe("DaemonHub", () => {
	it("runs several daemons side by side and routes each request to its own", async () => {
		const rec = recorder();
		const hub = new DaemonHub(rec.listener);
		const made: Record<string, FakeBackend> = {};
		const spec = (id: string, key = id): DaemonSpec => ({ id, label: id.toUpperCase(), key, make: (report) => (made[id] = new FakeBackend(id, report)) });

		await hub.sync([spec("local"), spec("srv")]);
		expect(made.local.started && made.srv.started).toBe(true);
		expect(rec.list().map((d) => [d.id, d.label, d.state.phase])).toEqual([
			["local", "LOCAL", "starting"],
			["srv", "SRV", "starting"],
		]);
		made.srv.ready();
		expect(rec.states.at(-1)).toEqual({ id: "srv", phase: "ready", ready: true });
		expect(hub.connection("srv")).toEqual({ baseUrl: "http://srv", token: "t" });
		expect(hub.connection("local")).toBeNull();
		expect(hub.isRemote("local")).toBe(false);
		expect(hub.isRemote("srv")).toBe(true);
		expect((await hub.request("srv", { method: "GET", path: "/api/v1/x" })).body).toBe("srv");
		expect((await hub.request("local", { method: "GET", path: "/api/v1/x" })).body).toBe("local");
		expect((await hub.request("gone", { method: "GET", path: "/api/v1/x" })).status).toBe(503);
	});

	it("keeps unchanged daemons running, replaces changed ones and stops dropped ones", async () => {
		const rec = recorder();
		const hub = new DaemonHub(rec.listener);
		const made: FakeBackend[] = [];
		const spec = (id: string, key = id): DaemonSpec => ({ id, label: id, key, make: (report) => made[made.push(new FakeBackend(`${id}/${key}`, report)) - 1] });

		await hub.sync([spec("local"), spec("a"), spec("b")]);
		const [local, a, b] = made;
		await hub.sync([spec("local"), spec("a", "new-token")]);
		expect(local.stopped).toBe(false);
		expect(a.stopped).toBe(true);
		expect(b.stopped).toBe(true);
		// A replaced daemon keeps its id, so only the dropped one is reported gone.
		expect(rec.removed).toEqual(["b"]);
		const a2 = made[3];
		expect(a2.name).toBe("a/new-token");
		expect(rec.list().map((d) => d.id)).toEqual(["local", "a"]);

		// Late reports from stopped backends are dropped.
		const before = rec.states.length;
		a.ready();
		b.ready();
		expect(rec.states.length).toBe(before);
		a2.ready();
		expect(rec.states.at(-1)).toEqual({ id: "a", phase: "ready", ready: true });

		await hub.stopAll();
		expect(local.stopped && a2.stopped).toBe(true);
	});
});
