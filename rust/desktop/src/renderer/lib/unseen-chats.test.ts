import { describe, expect, it } from "vitest";
import { nextUnseen } from "./unseen-chats";

const was = (entries: Record<string, string>) => new Map(Object.entries(entries));
const none = new Set<string>();

describe("nextUnseen", () => {
	it("marks a chat that finished while another page was open", () => {
		expect([...nextUnseen(new Set(), was({ a: "working" }), [{ id: "a", status: "idle" }], none)]).toEqual(["a"]);
	});

	it("does not mark the open chat", () => {
		expect(nextUnseen(new Set(), was({ a: "working" }), [{ id: "a", status: "idle" }], new Set(["a"])).size).toBe(0);
	});

	it("does not mark a chat open in a window of its own", () => {
		const next = nextUnseen(new Set(), was({ a: "working", b: "working" }), [
			{ id: "a", status: "idle" },
			{ id: "b", status: "idle" },
		], new Set(["home-open", "b"]));
		expect([...next]).toEqual(["a"]);
	});

	it("clears a mark once the chat is opened", () => {
		expect(nextUnseen(new Set(["a"]), was({ a: "idle" }), [{ id: "a", status: "idle" }], new Set(["a"])).size).toBe(0);
	});

	it("clears a mark when the chat works again", () => {
		expect(nextUnseen(new Set(["a"]), was({ a: "idle" }), [{ id: "a", status: "working" }], none).size).toBe(0);
	});

	it("leaves chats that were never working unmarked and keeps existing marks", () => {
		const next = nextUnseen(new Set(["b"]), was({ a: "idle", b: "idle" }), [
			{ id: "a", status: "idle" },
			{ id: "b", status: "idle" },
		], none);
		expect([...next]).toEqual(["b"]);
	});

	it("forgets chats that are gone", () => {
		expect(nextUnseen(new Set(["gone"]), new Map(), [{ id: "a", status: "idle" }], none).size).toBe(0);
	});

	it("keeps the marks of a daemon whose chats are not listed (down or loading)", () => {
		const next = nextUnseen(new Set(["srv:x", "local:gone"]), new Map(), [{ id: "local:a", status: "idle" }], none);
		expect([...next]).toEqual(["srv:x"]);
	});
});
