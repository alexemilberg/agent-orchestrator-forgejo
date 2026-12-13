import { describe, expect, it } from "vitest";
import { nextUnseen } from "./unseen-chats";

const was = (entries: Record<string, string>) => new Map(Object.entries(entries));

describe("nextUnseen", () => {
	it("marks a chat that finished while another page was open", () => {
		expect([...nextUnseen(new Set(), was({ a: "working" }), [{ id: "a", status: "idle" }], null)]).toEqual(["a"]);
	});

	it("does not mark the open chat", () => {
		expect(nextUnseen(new Set(), was({ a: "working" }), [{ id: "a", status: "idle" }], "a").size).toBe(0);
	});

	it("clears a mark once the chat is opened", () => {
		expect(nextUnseen(new Set(["a"]), was({ a: "idle" }), [{ id: "a", status: "idle" }], "a").size).toBe(0);
	});

	it("clears a mark when the chat works again", () => {
		expect(nextUnseen(new Set(["a"]), was({ a: "idle" }), [{ id: "a", status: "working" }], null).size).toBe(0);
	});

	it("leaves chats that were never working unmarked and keeps existing marks", () => {
		const next = nextUnseen(new Set(["b"]), was({ a: "idle", b: "idle" }), [
			{ id: "a", status: "idle" },
			{ id: "b", status: "idle" },
		], null);
		expect([...next]).toEqual(["b"]);
	});

	it("forgets chats that are gone", () => {
		expect(nextUnseen(new Set(["gone"]), new Map(), [{ id: "a", status: "idle" }], null).size).toBe(0);
	});
});
