import { describe, expect, it } from "vitest";
import type { BackgroundTask, BackgroundTasksResponse } from "../../shared/bridge";
import { BACKGROUND_POLL_BUSY_MS, BACKGROUND_POLL_IDLE_MS, backgroundPollMs, backgroundView, taskElapsedMs, taskHint, taskLabel } from "./background-tasks";

const task = (id: string, extra: Partial<BackgroundTask> = {}): BackgroundTask => ({
	id,
	kind: "shell",
	description: "",
	state: "running",
	stoppable: true,
	...extra,
});

const reading = (tasks: BackgroundTask[], availability: BackgroundTasksResponse["availability"] = "ready"): BackgroundTasksResponse => ({
	sessionId: "s",
	controllerGeneration: "1",
	availability,
	tasks,
});

describe("backgroundView", () => {
	it("lists running work oldest first, then what ended newest first", () => {
		const view = backgroundView(
			reading([
				task("b", { startedAt: "2026-12-11T10:05:00Z" }),
				task("x", { state: "completed", endedAt: "2026-12-11T10:01:00Z" }),
				task("a", { startedAt: "2026-12-11T10:00:00Z" }),
				task("y", { state: "stopped", endedAt: "2026-12-11T10:09:00Z" }),
			]),
		);
		expect(view.available).toBe(true);
		expect(view.running.map((t) => t.id)).toEqual(["a", "b"]);
		expect(view.ended.map((t) => t.id)).toEqual(["y", "x"]);
	});

	it("is unavailable before a reading and when the agent does not report", () => {
		expect(backgroundView(null)).toEqual({ available: false, running: [], ended: [] });
		expect(backgroundView(reading([], "unavailable")).available).toBe(false);
	});
});

describe("task text", () => {
	it("prefers the command and adds a description that says more", () => {
		const t = task("b1", { command: "npm run dev", description: "Start the dev server" });
		expect(taskLabel(t)).toBe("npm run dev");
		expect(taskHint(t)).toBe("Start the dev server");
		expect(taskHint(task("b2", { command: "sleep 60", description: "sleep 60" }))).toBeUndefined();
		expect(taskLabel(task("b3", { kind: "agent", description: "Review the parser" }))).toBe("Review the parser");
		expect(taskLabel(task("b4"))).toBe("b4");
	});
});

describe("taskElapsedMs", () => {
	it("counts to now while running and to the end once ended", () => {
		const now = Date.parse("2026-12-11T10:01:30Z");
		expect(taskElapsedMs(task("a", { startedAt: "2026-12-11T10:00:00Z" }), now)).toBe(90_000);
		expect(taskElapsedMs(task("a", { startedAt: "2026-12-11T10:00:00Z", endedAt: "2026-12-11T10:00:10Z" }), now)).toBe(10_000);
		expect(taskElapsedMs(task("a"), now)).toBeNull();
	});
});

describe("backgroundPollMs", () => {
	it("asks often while something runs or the agent works", () => {
		const idle = backgroundView(reading([]));
		expect(backgroundPollMs(idle, false)).toBe(BACKGROUND_POLL_IDLE_MS);
		expect(backgroundPollMs(idle, true)).toBe(BACKGROUND_POLL_BUSY_MS);
		expect(backgroundPollMs(backgroundView(reading([task("a")])), false)).toBe(BACKGROUND_POLL_BUSY_MS);
	});
});
