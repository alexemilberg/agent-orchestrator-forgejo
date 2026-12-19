import { describe, expect, it, vi } from "vitest";
import type { CloneEvent, CloneInput } from "../../shared/bridge";
import { cloneStatus, repositoryName, startCloneRun } from "./clone";

describe("cloneStatus", () => {
	it("names git's step, its percent and a retry", () => {
		expect(cloneStatus(null)).toBe("Starting the clone");
		expect(cloneStatus({ phase: "receiving_objects", attempt: 1, percent: 45 })).toBe("Receiving objects · 45%");
		expect(cloneStatus({ phase: "enumerating_objects", attempt: 1, percent: null })).toBe("Enumerating objects");
		expect(cloneStatus({ phase: "resolving_deltas", attempt: 2, percent: 10 })).toBe("Resolving deltas · 10% · attempt 2");
		expect(cloneStatus({ phase: "retrying", attempt: 2 })).toBe("Connection failed; retrying");
	});
});

describe("repositoryName", () => {
	it("names the folder like the daemon", () => {
		expect(repositoryName("https://github.com/acme/app.git")).toBe("app");
		expect(repositoryName("git@forgejo.example:acme/site.git")).toBe("site");
		expect(repositoryName("ssh://git@host:2222/acme/api/")).toBe("api");
		expect(repositoryName("not a url")).toBeNull();
		expect(repositoryName("ftp://x/y")).toBeNull();
		expect(repositoryName("")).toBeNull();
	});
});

function fakeBridge() {
	let listener: ((id: string, event: CloneEvent) => void) | null = null;
	let resolveStart!: (id: string) => void;
	const bridge = {
		startClone: vi.fn((_daemonId: string, _input: CloneInput) => new Promise<string>((r) => (resolveStart = r))),
		cancelClone: vi.fn(async () => {}),
		onCloneEvent: vi.fn((l: (id: string, event: CloneEvent) => void) => {
			listener = l;
			return () => {
				listener = null;
			};
		}),
	};
	return { bridge, emit: (id: string, event: CloneEvent) => listener?.(id, event), start: (id: string) => resolveStart(id), listening: () => listener !== null };
}

describe("startCloneRun", () => {
	it("keeps frames that arrive before the id, and ignores other clones", async () => {
		const { bridge, emit, start, listening } = fakeBridge();
		const progress = vi.fn();
		const run = startCloneRun(bridge, "local", { remoteUrl: "u" }, progress);
		emit("c1", { progress: { phase: "receiving_objects", attempt: 1, percent: 5 } });
		emit("other", { error: { error: "x", code: "X", message: "not mine" } });
		start("c1");
		await Promise.resolve();
		emit("c1", { result: { path: "/data/repos/u", remoteUrl: "u", preparationId: "p" } });
		await expect(run.done).resolves.toEqual({ result: { path: "/data/repos/u", remoteUrl: "u", preparationId: "p" } });
		expect(progress).toHaveBeenCalledWith({ phase: "receiving_objects", attempt: 1, percent: 5 });
		expect(listening()).toBe(false);
		// On the daemon it was asked for.
		expect(bridge.startClone.mock.calls[0]).toEqual(["local", { remoteUrl: "u" }]);
	});

	it("cancels on the daemon, also when cancelled before the id came back", async () => {
		const first = fakeBridge();
		const run = startCloneRun(first.bridge, "local", { remoteUrl: "u" }, () => {});
		run.cancel();
		await expect(run.done).resolves.toEqual({ cancelled: true });
		first.start("c9");
		await Promise.resolve();
		expect(first.bridge.cancelClone).toHaveBeenCalledWith("c9");

		const second = fakeBridge();
		const later = startCloneRun(second.bridge, "local", { remoteUrl: "u" }, () => {});
		second.start("c2");
		await Promise.resolve();
		later.cancel();
		expect(second.bridge.cancelClone).toHaveBeenCalledWith("c2");
		await expect(later.done).resolves.toEqual({ cancelled: true });
	});
});
