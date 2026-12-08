import { describe, expect, it } from "vitest";
import type { ConversationActivity, ConversationSnapshot, SessionView } from "../../shared/bridge";
import { activityFeed, buildInspector, changedFiles, chatStatus, displayPath, formatDuration, latestPlan } from "./inspector";

const base: ConversationSnapshot = { conversationId: "c", sessionId: "c", controller: "ready", title: "", latestSequence: 0, turns: [], messages: [], activities: [] };
const session: SessionView = {
	id: "s",
	projectId: "p",
	displayName: "",
	mode: "chat",
	harness: "claude-code",
	status: "idle",
	displayStatus: "Idle",
	activity: { state: "idle", lastActivityAt: "" },
	isTerminated: false,
	workspacePath: "C:\\wt\\s",
	createdAt: "",
	updatedAt: "",
} as SessionView;

const act = (id: string, sequence: number, activityKind: string, status: string, summary: string, detail: ConversationActivity["detail"] = {}, turnId = "t1"): ConversationActivity => ({
	kind: "activity",
	id,
	sequence,
	revision: 1,
	activityKind,
	status,
	summary,
	createdAt: "2026-12-07T10:00:00Z",
	turnId,
	detail,
});

describe("chatStatus", () => {
	it("puts a pending permission request above working", () => {
		const conv = { ...base, controller: "busy", activities: [act("a", 1, "approval", "pending", "Edit x")] };
		expect(chatStatus(session, conv).tone).toBe("waiting");
	});

	it("reads busy, connecting, asleep, ready and ended", () => {
		expect(chatStatus(session, { ...base, controller: "busy" }).tone).toBe("working");
		expect(chatStatus(session, null).tone).toBe("starting");
		expect(chatStatus(session, { ...base, controller: "hibernated" }).tone).toBe("asleep");
		expect(chatStatus(session, base).tone).toBe("idle");
		expect(chatStatus({ ...session, isTerminated: true }, { ...base, controller: "busy" }).tone).toBe("ended");
	});
});

describe("latestPlan", () => {
	it("takes the newest plan and counts finished steps", () => {
		const plan = latestPlan([
			act("p1", 1, "plan", "completed", "Plan", { entries: [{ content: "old", status: "pending", priority: "medium" }] }),
			act("p2", 3, "plan", "completed", "Plan", {
				entries: [
					{ content: "a", status: "completed", priority: "medium" },
					{ content: "b", status: "in_progress", priority: "medium" },
				],
			}),
		]);
		expect(plan).toEqual({ entries: [{ content: "a", status: "completed" }, { content: "b", status: "in_progress" }], done: 1, total: 2 });
	});

	it("is null without a plan", () => {
		expect(latestPlan([])).toBeNull();
	});
});

describe("displayPath", () => {
	it("makes paths in the worktree relative, across slashes and drive-letter case", () => {
		expect(displayPath("c:\\WT\\s\\src\\lib.rs", "C:\\wt\\s")).toBe("src/lib.rs");
		expect(displayPath("/home/a/wt/s/x.ts", "/home/a/wt/s/")).toBe("x.ts");
		expect(displayPath("/elsewhere/x.ts", "/home/a/wt/s")).toBe("/elsewhere/x.ts");
		expect(displayPath("/home/a/wt/s2/x.ts", "/home/a/wt/s")).toBe("/home/a/wt/s2/x.ts");
	});
});

describe("changedFiles", () => {
	it("groups edits by file, newest first, skipping failed ones and falling back to the title", () => {
		const files = changedFiles(
			[
				act("e1", 1, "file_change", "completed", "Edit a", { locations: ["C:\\wt\\s\\src\\a.rs"] }),
				act("e2", 2, "file_change", "failed", "Edit b", { locations: ["C:\\wt\\s\\src\\b.rs"] }),
				act("e3", 3, "file_change", "completed", "Edit src/lib.rs"),
				act("e4", 4, "file_change", "running", "Edit a", { locations: ["C:\\wt\\s\\src\\a.rs"] }),
				act("c1", 5, "command", "completed", "ls"),
			],
			"C:\\wt\\s",
		);
		expect(files).toEqual([
			{ path: "src/a.rs", edits: 2, running: true },
			{ path: "src/lib.rs", edits: 1, running: false },
		]);
	});

	it("adds up each edit's diff, keeping a created file added", () => {
		const diff = (path: string, status: string, additions: number, deletions: number) => ({ path: `C:\\wt\\s\\${path}`, status, additions, deletions });
		const files = changedFiles(
			[
				act("e1", 1, "file_change", "completed", "Write new.rs", { locations: ["C:\\wt\\s\\new.rs"], diff: [diff("new.rs", "added", 10, 0)] }),
				act("e2", 2, "file_change", "completed", "Edit a.rs", { locations: ["C:\\wt\\s\\a.rs"], diff: [diff("a.rs", "modified", 3, 1)] }),
				act("e3", 3, "file_change", "failed", "Edit a.rs", { locations: ["C:\\wt\\s\\a.rs"], diff: [diff("a.rs", "modified", 50, 50)] }),
				act("e4", 4, "file_change", "completed", "Edit new.rs", { locations: ["C:\\wt\\s\\new.rs"], diff: [diff("new.rs", "modified", 2, 4)] }, "t2"),
				// A diff without locations still names the file.
				act("e5", 5, "file_change", "completed", "Edit", { diff: [diff("old.rs", "deleted", 0, 7)] }, "t2"),
			],
			"C:\\wt\\s",
		);
		expect(files).toEqual([
			{ path: "old.rs", edits: 1, running: false, status: "deleted", additions: 0, deletions: 7 },
			{ path: "new.rs", edits: 2, running: false, status: "added", additions: 12, deletions: 4 },
			{ path: "a.rs", edits: 1, running: false, status: "modified", additions: 3, deletions: 1 },
		]);
	});
});

describe("activityFeed", () => {
	it("lists tools, permissions and turn ends newest first, leaving thinking and plans out", () => {
		const feed = activityFeed({
			...base,
			turns: [{ id: "t1", state: "completed", requestedAt: "", startedAt: "2026-12-07T10:00:00Z", completedAt: "2026-12-07T10:01:05Z", anchorSequence: 1 }],
			messages: [{ kind: "message", id: "m", sequence: 7, revision: 1, role: "assistant", origin: "agent", text: "done", streaming: false, createdAt: "", turnId: "t1" }],
			activities: [
				act("r", 2, "reasoning", "completed", "Thinking"),
				act("c", 3, "command", "completed", "cargo test"),
				act("x", 4, "approval", "resolved", "Edit a", { options: [{ id: "ok", name: "Allow", kind: "allow_once" }], decision: "ok" }),
				act("p", 5, "plan", "completed", "Plan"),
				act("e", 6, "file_change", "failed", "Edit a"),
			],
		});
		expect(feed.map((e) => [e.key, e.label, e.tone])).toEqual([
			["turn-t1", "Turn finished in 1m 05s", "good"],
			["e", "Edit a", "bad"],
			["x", "Allow: Edit a", "good"],
			["c", "cargo test", "good"],
		]);
	});
});

describe("buildInspector", () => {
	it("summarises the newest turn's tool calls", () => {
		const model = buildInspector(session, {
			...base,
			controller: "busy",
			turns: [
				{ id: "t0", state: "completed", requestedAt: "", anchorSequence: 1 },
				{ id: "t1", state: "running", requestedAt: "r", startedAt: "s", anchorSequence: 3 },
			],
			activities: [act("c0", 2, "command", "completed", "ls", {}, "t0"), act("c1", 4, "command", "running", "cargo build"), act("th", 5, "reasoning", "completed", "Thinking")],
		});
		expect(model.turn).toMatchObject({ id: "t1", startedAt: "s", tools: 1, running: true });
		expect(model.turnCount).toBe(2);
		expect(model.commands).toBe(2);
	});
});

describe("formatDuration", () => {
	it("reads seconds, minutes and hours", () => {
		expect(formatDuration(4_200)).toBe("4s");
		expect(formatDuration(125_000)).toBe("2m 05s");
		expect(formatDuration(4_320_000)).toBe("1h 12m");
		expect(formatDuration(-1)).toBe("0s");
	});
});

describe("buildInspector feed", () => {
	it("keeps the newest five and counts the rest", () => {
		const activities = Array.from({ length: 8 }, (_, i) => act(`c${i}`, i + 1, "command", "completed", `cmd ${i}`));
		const model = buildInspector(session, { ...base, activities });
		expect(model.feed.map((e) => e.key)).toEqual(["c7", "c6", "c5", "c4", "c3"]);
		expect(model.feedTotal).toBe(8);
	});
});
