import { describe, expect, it } from "vitest";
import type { ConversationActivity, ConversationMessage, ConversationSnapshot, ConversationTurn } from "../../shared/bridge";
import { buildTimeline, groupToolCalls, presentTimeline, queuedMessages, workLabel, type TimelineEntry, type TimelineItem } from "./timeline";

const base: ConversationSnapshot = { conversationId: "c", sessionId: "c", controller: "ready", title: "", latestSequence: 0, turns: [], messages: [], activities: [] };
const msg = (id: string, sequence: number, turnId: string, role: "user" | "assistant" = "user") =>
	({ kind: "message", id, sequence, revision: 1, role, origin: "human", text: id, streaming: false, createdAt: "", turnId }) as const;
const act = (id: string, sequence: number, turnId: string) =>
	({ kind: "activity", id, sequence, revision: 1, activityKind: "command", status: "completed", summary: id, createdAt: "", turnId }) as const;

describe("buildTimeline", () => {
	it("is empty without a conversation", () => {
		expect(buildTimeline(null)).toEqual([]);
	});

	it("interleaves messages and activities by sequence", () => {
		const keys = buildTimeline({
			...base,
			turns: [{ id: "t1", state: "completed", requestedAt: "", anchorSequence: 1 }],
			messages: [msg("m1", 2, "t1"), msg("m3", 5, "t1", "assistant")],
			activities: [act("a1", 3, "t1"), act("a2", 4, "t1")],
		}).map((i) => i.key);
		expect(keys).toEqual(["m1", "a1", "a2", "m3"]);
	});

	it("notes a turn that did not complete right after its last item", () => {
		const items = buildTimeline({
			...base,
			turns: [
				{ id: "t1", state: "interrupted", requestedAt: "", anchorSequence: 1 },
				{ id: "t2", state: "failed", requestedAt: "", anchorSequence: 4, errorMessage: "boom" },
				{ id: "t3", state: "completed", requestedAt: "", anchorSequence: 6 },
			],
			messages: [msg("m1", 2, "t1"), msg("m2", 5, "t2"), msg("m3", 7, "t3")],
			activities: [act("a1", 3, "t1")],
		});
		expect(items.map((i) => i.key)).toEqual(["m1", "a1", "end-t1", "m2", "end-t2", "m3"]);
	});

	it("leaves out a message still queued, and lists it in queuedMessages", () => {
		const conversation: ConversationSnapshot = {
			...base,
			turns: [
				{ id: "t1", state: "running", requestedAt: "", anchorSequence: 1 },
				{ id: "t2", state: "queued", requestedAt: "", anchorSequence: 3 },
				{ id: "t3", state: "queued", requestedAt: "", anchorSequence: 5 },
			],
			messages: [msg("m1", 1, "t1"), msg("q2", 3, "t2"), msg("q3", 5, "t3")],
			activities: [act("a1", 2, "t1"), act("a2", 4, "t1")],
		};
		expect(buildTimeline(conversation).map((i) => i.key)).toEqual(["m1", "a1", "a2"]);
		expect(queuedMessages(conversation).map((m) => m.id)).toEqual(["q2", "q3"]);
	});

	it("moves a message sent mid-turn to just before its own turn's reply", () => {
		const items = buildTimeline({
			...base,
			turns: [
				{ id: "t1", state: "interrupted", requestedAt: "", anchorSequence: 1 },
				{ id: "t2", state: "completed", requestedAt: "", anchorSequence: 3 },
			],
			messages: [msg("m1", 1, "t1"), msg("m2", 3, "t2"), msg("r2", 5, "t2", "assistant")],
			activities: [act("a1", 2, "t1"), act("a2", 4, "t1")],
		});
		expect(items.map((i) => i.key)).toEqual(["m1", "a1", "a2", "end-t1", "m2", "r2"]);
	});

	it("keeps a started turn's message at the bottom until it replies", () => {
		const items = buildTimeline({
			...base,
			turns: [
				{ id: "t1", state: "completed", requestedAt: "", anchorSequence: 1 },
				{ id: "t2", state: "running", requestedAt: "", anchorSequence: 3 },
			],
			messages: [msg("m1", 1, "t1"), msg("m2", 3, "t2"), msg("r1", 4, "t1", "assistant")],
			activities: [act("a1", 2, "t1")],
		});
		expect(items.map((i) => i.key)).toEqual(["m1", "a1", "r1", "m2"]);
	});

	it("places the note at the turn's anchor when it has no items", () => {
		const items = buildTimeline({ ...base, turns: [{ id: "t1", state: "failed", requestedAt: "", anchorSequence: 3 }], messages: [msg("m0", 4, "x")] });
		expect(items.map((i) => i.key)).toEqual(["end-t1", "m0"]);
	});
});

const turn = (id: string, state: string): ConversationTurn => ({ id, state, requestedAt: "", anchorSequence: 1 });
const message = (id: string, sequence: number, turnId: string, role: "user" | "assistant", text = id, streaming = false): ConversationMessage =>
	({ kind: "message", id, sequence, revision: 1, role, origin: role === "user" ? "human" : "provider", text, streaming, createdAt: "", turnId });
const activity = (id: string, sequence: number, turnId: string, activityKind: string, status = "completed", summary = id): ConversationActivity =>
	({ kind: "activity", id, sequence, revision: 1, activityKind, status, summary, createdAt: "", turnId });

function row(item: ConversationMessage | ConversationActivity): TimelineItem {
	return item.kind === "message" ? { key: item.id, at: item.sequence, kind: "message", message: item } : { key: item.id, at: item.sequence, kind: "activity", activity: item };
}

function shape(entries: TimelineEntry[]): string[] {
	return entries.map((entry) =>
		entry.kind === "work" ? `work:${entry.items.map((item) => item.key).join("+")}` : entry.kind === "tools" ? `tools:${entry.items.map((item) => item.key).join("+")}` : entry.key,
	);
}

describe("presentTimeline", () => {
	it("leaves a running turn's tools and reasoning in the list", () => {
		const items = [
			row(message("u", 1, "t1", "user", "Fix it")),
			row(activity("think", 2, "t1", "reasoning", "running", "Thinking")),
			row(activity("read", 3, "t1", "mcp_tool", "running", "Read src/lib.rs")),
		];
		expect(shape(presentTimeline(items, [turn("t1", "running")]))).toEqual(["u", "think", "read"]);
	});

	it("groups a running turn's back-to-back tool calls, leaving reasoning, notes and a lone call as rows", () => {
		const items = [
			row(message("u", 1, "t1", "user", "Fix it")),
			row(activity("think", 2, "t1", "reasoning", "completed", "Thinking")),
			row(activity("read", 3, "t1", "mcp_tool", "completed", "Read src/lib.rs")),
			row(activity("grep", 4, "t1", "command", "completed", "rg parse")),
			row(activity("edit", 5, "t1", "file_change", "running", "Edit src/lib.rs")),
			row(message("note", 6, "t1", "assistant", "Now the tests.")),
			row(activity("test", 7, "t1", "command", "running", "cargo test")),
			row(activity("ask", 8, "t1", "approval", "pending", "Run cargo fmt")),
		];
		expect(shape(presentTimeline(items, [turn("t1", "running")]))).toEqual(["u", "think", "tools:read+grep+edit", "note", "test", "ask"]);
	});

	it("groups tool calls inside the folded work too", () => {
		const items = [
			row(activity("think", 1, "t", "reasoning")),
			row(activity("read", 2, "t", "mcp_tool")),
			row(activity("grep", 3, "t", "command")),
			row(activity("think2", 4, "t", "reasoning")),
			row(activity("edit", 5, "t", "file_change")),
		];
		expect(shape(groupToolCalls(items))).toEqual(["think", "tools:read+grep", "think2", "edit"]);
	});

	it("leaves the work in the list while the answer is still streaming", () => {
		const items = [
			row(message("u", 1, "t1", "user", "Fix it")),
			row(activity("read", 2, "t1", "mcp_tool", "completed", "Read src/lib.rs")),
			row(message("a", 3, "t1", "assistant", "The parser ", true)),
		];
		expect(shape(presentTimeline(items, [turn("t1", "running")]))).toEqual(["u", "read", "a"]);
	});

	it("folds tools, reasoning and notes between them once the answer is in", () => {
		const items = [
			row(message("u", 1, "t1", "user", "Fix it")),
			row(activity("think", 2, "t1", "reasoning", "completed", "Thinking")),
			row(message("note", 3, "t1", "assistant", "I'll read the parser.")),
			row(activity("read", 4, "t1", "mcp_tool", "completed", "Read src/lib.rs")),
			row(activity("edit", 5, "t1", "file_change", "completed", "Edit src/lib.rs")),
			row(message("a1", 6, "t1", "assistant", "Empty input returns")),
			row(message("a2", 7, "t1", "assistant", " the default tree.")),
		];
		const entries = presentTimeline(items, [turn("t1", "running")]);
		expect(shape(entries)).toEqual(["u", "work:think+note+read+edit", "a1", "a2"]);
		const work = entries[1]!;
		expect(work.kind === "work" && workLabel(work.items)).toBe("Thought · 2 tool calls");
	});

	it("folds a finished turn that never wrote an answer, and keeps a stop note", () => {
		const items = [
			row(message("u", 1, "t1", "user", "Run the tests")),
			row(activity("test", 2, "t1", "command", "cancelled", "cargo test")),
			{ key: "end-t1", at: 2.5, kind: "turn-end" as const, turn: turn("t1", "interrupted") },
		];
		expect(shape(presentTimeline(items, [turn("t1", "interrupted")]))).toEqual(["u", "work:test", "end-t1"]);
	});

	it("keeps a pending decision and a system note outside the fold", () => {
		const items = [
			row(message("u", 1, "t1", "user", "Edit it")),
			row(activity("read", 2, "t1", "mcp_tool", "completed", "Read src/lib.rs")),
			row(activity("ask", 3, "t1", "approval", "pending", "Edit src/lib.rs")),
			row(activity("note", 4, "t1", "system", "completed", "Resumed the agent")),
			row(message("a", 5, "t1", "assistant", "Done.")),
		];
		expect(shape(presentTimeline(items, [turn("t1", "completed")]))).toEqual(["u", "work:read", "ask", "note", "a"]);
	});

	it("folds each side of a later message from the user on its own", () => {
		const items = [
			row(message("u1", 1, "t1", "user", "Look")),
			row(activity("read", 2, "t1", "command", "completed", "ls")),
			row(message("u2", 3, "t1", "user", "Now change it")),
			row(activity("edit", 4, "t1", "file_change", "completed", "Edit src/lib.rs")),
			row(message("a", 5, "t1", "assistant", "Changed.")),
		];
		expect(shape(presentTimeline(items, [turn("t1", "completed")]))).toEqual(["u1", "work:read", "u2", "work:edit", "a", "files:t1"]);
	});

	it("does not fold a turn that went back to a tool after its answer", () => {
		const items = [
			row(message("u", 1, "t1", "user", "Fix it")),
			row(activity("read", 2, "t1", "mcp_tool", "completed", "Read src/lib.rs")),
			row(message("a", 3, "t1", "assistant", "One more check.")),
			row(activity("test", 4, "t1", "command", "running", "cargo test")),
		];
		expect(shape(presentTimeline(items, [turn("t1", "running")]))).toEqual(["u", "read", "a", "test"]);
	});

	it("folds an earlier turn without touching the one still running", () => {
		const items = [
			row(message("u1", 1, "t1", "user", "First")),
			row(activity("read", 2, "t1", "mcp_tool", "completed", "Read src/lib.rs")),
			row(message("a1", 3, "t1", "assistant", "Done.")),
			row(message("u2", 4, "t2", "user", "Next")),
			row(activity("think", 5, "t2", "reasoning", "running", "Thinking")),
		];
		expect(shape(presentTimeline(items, [turn("t1", "completed"), turn("t2", "running")]))).toEqual(["u1", "work:read", "a1", "u2", "think"]);
	});
});

describe("a turn's changed files", () => {
	const diff = {
		files: [
			{ path: "/w/src/new.rs", status: "added", additions: 4, deletions: 0 },
			{ path: "/w/src/lib.rs", status: "modified", additions: 2, deletions: 1 },
		],
	};
	const edited = [
		row(message("u", 1, "t1", "user", "Fix it")),
		row(activity("edit", 2, "t1", "file_change", "completed", "Edit src/lib.rs")),
		row(message("a", 3, "t1", "assistant", "Fixed.")),
	];
	const files = (entries: TimelineEntry[]) => entries.flatMap((e) => (e.kind === "files" ? [e.files] : []));

	it("follow a finished turn's answer, from the turn's diff", () => {
		const entries = presentTimeline(edited, [{ ...turn("t1", "completed"), diff }]);
		expect(shape(entries)).toEqual(["u", "work:edit", "a", "files:t1"]);
		expect(files(entries)).toEqual([diff.files]);
	});

	it("wait for the turn to end", () => {
		expect(shape(presentTimeline(edited, [{ ...turn("t1", "running"), diff }]))).toEqual(["u", "work:edit", "a"]);
	});

	it("come before the note on how a stopped turn ended", () => {
		const items = [...edited, { key: "end-t1", at: 3.5, kind: "turn-end" as const, turn: turn("t1", "interrupted") }];
		expect(shape(presentTimeline(items, [{ ...turn("t1", "interrupted"), diff }]))).toEqual(["u", "work:edit", "a", "files:t1", "end-t1"]);
	});

	it("are not shown for a turn that edited nothing", () => {
		const items = [row(message("u", 1, "t1", "user", "Hi")), row(message("a", 2, "t1", "assistant", "Hello."))];
		expect(shape(presentTimeline(items, [turn("t1", "completed")]))).toEqual(["u", "a"]);
	});

	it("fall back to where the edit tools wrote, once per file, leaving out failed edits", () => {
		const located = (id: string, sequence: number, status: string, locations: string[]): ConversationActivity => ({
			...activity(id, sequence, "t1", "file_change", status, `Edit ${id}`),
			detail: { locations },
		});
		const items = [
			row(message("u", 1, "t1", "user", "Fix it")),
			row(located("e1", 2, "completed", ["/w/a.rs"])),
			row(located("e2", 3, "failed", ["/w/rejected.rs"])),
			row(located("e3", 4, "completed", ["/w/b.rs", "/w/a.rs"])),
			row(activity("ls", 5, "t1", "command")),
			row(message("a", 6, "t1", "assistant", "Done.")),
		];
		expect(files(presentTimeline(items, [turn("t1", "completed")]))).toEqual([[{ path: "/w/a.rs" }, { path: "/w/b.rs" }]]);
	});

	it("show once, after the last of a turn's rows", () => {
		const items = [
			row(message("u1", 1, "t1", "user", "First")),
			row(activity("edit", 2, "t1", "file_change", "completed", "Edit src/lib.rs")),
			row(message("x", 3, "t2", "user", "Meanwhile")),
			row(message("a1", 4, "t1", "assistant", "Done.")),
		];
		expect(shape(presentTimeline(items, [{ ...turn("t1", "completed"), diff }, turn("t2", "queued")]))).toEqual(["u1", "work:edit", "x", "a1", "files:t1"]);
	});
});

describe("workLabel", () => {
	it("names thinking on its own, and a plan when that is all there is", () => {
		expect(workLabel([row(activity("think", 1, "t", "reasoning"))])).toBe("Thought");
		expect(workLabel([row(activity("plan", 1, "t", "plan"))])).toBe("Plan");
		expect(workLabel([row(message("n", 1, "t", "assistant", "Looking."))])).toBe("Worked");
	});
});
