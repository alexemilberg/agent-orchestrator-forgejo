import { describe, expect, it } from "vitest";
import type { ConversationSnapshot } from "../../shared/bridge";
import { buildTimeline } from "./timeline";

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

	it("places the note at the turn's anchor when it has no items", () => {
		const items = buildTimeline({ ...base, turns: [{ id: "t1", state: "failed", requestedAt: "", anchorSequence: 3 }], messages: [msg("m0", 4, "x")] });
		expect(items.map((i) => i.key)).toEqual(["end-t1", "m0"]);
	});
});
