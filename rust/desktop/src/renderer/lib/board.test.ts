import { describe, expect, it } from "vitest";
import type { SessionView } from "../../shared/bridge";
import { boardLanes, canDrop, cardLane, staleIdeaIds, type BoardCard } from "./board";
import type { Idea } from "./ideas";

const chat = (id: string, extra: Partial<SessionView> = {}): SessionView => ({
	id,
	projectId: "local:p",
	displayName: id,
	mode: "chat",
	harness: "claude-code",
	status: "idle",
	displayStatus: "Idle",
	activity: { state: "idle", lastActivityAt: "" },
	isTerminated: false,
	createdAt: "2026-12-19T00:00:00Z",
	updatedAt: "2026-12-19T00:00:00Z",
	...extra,
});
const idea = (id: string, extra: Partial<Idea> = {}): Idea => ({ id, text: id, projectId: null, createdAt: "2026-12-19T00:00:00Z", ...extra });
const keys = (cards: BoardCard[]) => cards.map((c) => c.key);

describe("boardLanes", () => {
	it("shows every chat in the lane its state says, and every idea", () => {
		const lanes = boardLanes(
			[idea("i1"), idea("i2", { closed: "wont_do", closedAt: "2026-12-19T03:00:00Z" }), idea("i3", { sessionId: "local:c1" })],
			[
				chat("local:c1"),
				chat("local:c2", { endsAt: "2026-12-19T12:00:00Z" }),
				chat("local:c3", { doneAt: "2026-12-19T02:00:00Z" }),
				chat("local:c4", { isTerminated: true, updatedAt: "2026-12-19T13:00:00Z" }),
			],
		);
		expect(keys(lanes.ideas)).toEqual(["idea:i1"]);
		expect(keys(lanes.started)).toEqual(["chat:local:c1"]);
		// An ended chat (c4) has been cleaned up: it is off the board.
		expect(keys(lanes.done)).toEqual(["chat:local:c2"]);
		expect(keys(lanes.wont_do)).toEqual(["idea:i2", "chat:local:c3"]);
		// The chat started from an idea is one card, and knows its idea.
		const c1 = lanes.started[0];
		expect(c1.kind === "chat" && c1.idea?.id).toBe("i3");
	});

	it("drops ideas closed as done once the 12-hour window has passed", () => {
		const now = Date.parse("2026-12-19T20:00:00Z");
		const lanes = boardLanes(
			[
				idea("recent", { closed: "done", closedAt: "2026-12-19T10:00:00Z" }),
				idea("old", { closed: "done", closedAt: "2026-12-19T07:59:00Z" }),
				idea("set-aside", { closed: "wont_do", closedAt: "2026-12-01T00:00:00Z" }),
			],
			[],
			now,
		);
		expect(keys(lanes.done)).toEqual(["idea:recent"]);
		// Won't do keeps its cards: they are ideas parked, not finished.
		expect(keys(lanes.wont_do)).toEqual(["idea:set-aside"]);
	});

	it("keeps an idea whose chat is not loaded where it was", () => {
		const lanes = boardLanes([idea("i1", { sessionId: "other:c9", startedAt: "t" })], []);
		expect(keys(lanes.started)).toEqual(["idea:i1"]);
	});
});

describe("staleIdeaIds", () => {
	it("picks expired done ideas and ideas whose chat has ended, nothing else", () => {
		const now = Date.parse("2026-12-19T20:00:00Z");
		const stale = staleIdeaIds(
			[
				idea("expired", { closed: "done", closedAt: "2026-12-19T07:00:00Z" }),
				idea("no-close-time", { closed: "done", createdAt: "2026-12-18T00:00:00Z" }),
				idea("recent", { closed: "done", closedAt: "2026-12-19T19:00:00Z" }),
				idea("parked", { closed: "wont_do", closedAt: "2026-12-01T00:00:00Z" }),
				idea("finished", { sessionId: "local:ended" }),
				idea("running", { sessionId: "local:open" }),
				idea("unloaded", { sessionId: "other:gone" }),
				idea("waiting"),
			],
			[chat("local:ended", { isTerminated: true }), chat("local:open")],
			now,
		);
		expect(stale).toEqual(["expired", "no-close-time", "finished"]);
	});
});

describe("canDrop", () => {
	const card = (session: SessionView): BoardCard => ({ key: session.id, kind: "chat", session });
	it("moves open, done and archived chats between Started, Done and Won't do", () => {
		const open = card(chat("a"));
		expect(cardLane(open)).toBe("started");
		expect(["ideas", "started", "done", "wont_do"].map((l) => canDrop(open, l as never))).toEqual([false, false, true, true]);
		const done = card(chat("b", { endsAt: "t" }));
		expect(canDrop(done, "started")).toBe(true);
		expect(canDrop(done, "done")).toBe(false);
	});

	it("leaves ended chats and ideas with unloaded chats in place", () => {
		const ended = card(chat("c", { isTerminated: true }));
		expect(["ideas", "started", "done", "wont_do"].some((l) => canDrop(ended, l as never))).toBe(false);
		const orphan: BoardCard = { key: "i", kind: "idea", idea: idea("i", { sessionId: "x:y" }) };
		expect(canDrop(orphan, "done")).toBe(false);
	});

	it("lets an idea go anywhere, and reorder in Ideas", () => {
		const waiting: BoardCard = { key: "i", kind: "idea", idea: idea("i") };
		expect(["ideas", "started", "done", "wont_do"].every((l) => canDrop(waiting, l as never))).toBe(true);
	});
});
