import { describe, expect, it } from "vitest";
import type { ConversationActivity, ConversationMessage, ConversationSnapshot } from "../../shared/bridge";
import { reuseUnchanged } from "./snapshot-reuse";

const message = (id: string, revision: number, text: string): ConversationMessage => ({
	kind: "message",
	id,
	sequence: 1,
	revision,
	role: "assistant",
	origin: "provider",
	text,
	streaming: true,
	createdAt: "2026-12-07T00:00:00Z",
	turnId: "t1",
});

const activity = (id: string, revision: number, status: string): ConversationActivity => ({
	kind: "activity",
	id,
	sequence: 2,
	revision,
	activityKind: "command",
	status,
	summary: "ls",
	createdAt: "2026-12-07T00:00:00Z",
	turnId: "t1",
});

function snapshot(over: Partial<ConversationSnapshot> = {}): ConversationSnapshot {
	return {
		conversationId: "c",
		sessionId: "s",
		controller: "busy",
		title: "",
		latestSequence: 2,
		turns: [{ id: "t1", state: "running", requestedAt: "2026-12-07T00:00:00Z", anchorSequence: 1 }],
		messages: [message("m1", 1, "Hi"), message("m2", 3, "Streaming")],
		activities: [activity("a1", 1, "completed")],
		...over,
	};
}

describe("reuseUnchanged", () => {
	it("returns the previous snapshot when nothing changed", () => {
		const prev = snapshot();
		expect(reuseUnchanged(prev, structuredClone(prev))).toBe(prev);
	});

	it("keeps unchanged rows and takes the changed ones", () => {
		const prev = snapshot();
		const next = snapshot({ messages: [message("m1", 1, "Hi"), message("m2", 4, "Streaming more")] });
		const got = reuseUnchanged(prev, next);
		expect(got).not.toBe(prev);
		expect(got.messages[0]).toBe(prev.messages[0]);
		expect(got.messages[1]).toBe(next.messages[1]);
		expect(got.activities).toBe(prev.activities);
		expect(got.turns).toBe(prev.turns);
	});

	it("sees a new row, a changed turn and a changed top-level field", () => {
		const prev = snapshot();
		const added = reuseUnchanged(prev, snapshot({ activities: [activity("a1", 1, "completed"), activity("a2", 1, "running")] }));
		expect(added.activities).toHaveLength(2);
		expect(added.activities[0]).toBe(prev.activities[0]);

		const turn = reuseUnchanged(prev, snapshot({ turns: [{ ...prev.turns[0]!, state: "completed" }] }));
		expect(turn.turns[0]!.state).toBe("completed");
		expect(turn.messages).toBe(prev.messages);

		const controller = reuseUnchanged(prev, snapshot({ controller: "ready" }));
		expect(controller).not.toBe(prev);
		expect(controller.controller).toBe("ready");
	});

	it("reuses nothing across chats", () => {
		const prev = snapshot();
		const other = snapshot({ sessionId: "other" });
		expect(reuseUnchanged(prev, other)).toBe(other);
	});
});
