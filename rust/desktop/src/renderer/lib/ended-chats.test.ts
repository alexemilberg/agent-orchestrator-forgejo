import { describe, expect, it } from "vitest";
import type { SessionView } from "../../shared/bridge";
import { endsAtLabel, sidebarChats, splitChats } from "./ended-chats";

function chat(id: string, state: "open" | "done" | "ended" | "done-working" = "open"): SessionView {
	const isTerminated = state === "ended";
	const status = { open: "idle", done: "done", ended: "terminated", "done-working": "working" }[state];
	return {
		id,
		projectId: "app",
		displayName: "",
		mode: "chat",
		harness: "claude-code",
		status,
		displayStatus: status,
		activity: { state: isTerminated ? "exited" : "idle", lastActivityAt: "" },
		isTerminated,
		...(state.startsWith("done") ? { doneAt: "2026-12-15T10:00:00Z" } : {}),
		createdAt: "",
		updatedAt: "",
		branch: `orchestrator/${id}`,
	};
}

const chats = [chat("a"), chat("b", "ended"), chat("c"), chat("d", "ended"), chat("e", "done"), chat("f", "done-working")];

describe("sidebarChats", () => {
	it("hides ended and done chats", () => {
		expect(sidebarChats(chats, null).map((s) => s.id)).toEqual(["a", "c", "f"]);
	});

	it("keeps the ended or done chat on screen, in its place", () => {
		expect(sidebarChats(chats, "b").map((s) => s.id)).toEqual(["a", "b", "c", "f"]);
		expect(sidebarChats(chats, "e").map((s) => s.id)).toEqual(["a", "c", "e", "f"]);
	});
});

describe("splitChats", () => {
	it("splits open, archived and done (ended), keeping the order", () => {
		const { open, archived, done } = splitChats(chats);
		expect(open.map((s) => s.id)).toEqual(["a", "c", "f"]);
		expect(archived.map((s) => s.id)).toEqual(["e"]);
		expect(done.map((s) => s.id)).toEqual(["b", "d"]);
	});

	it("counts a chat marked done as done, also while its agent is busy", () => {
		const finishing = { ...chat("g"), status: "done", endsAt: "2026-12-16T10:00:00Z" };
		const busy = { ...chat("h"), status: "working", endsAt: "2026-12-16T10:00:00Z" };
		const { open, done } = splitChats([finishing, busy, chat("a")]);
		expect(open.map((s) => s.id)).toEqual(["a"]);
		expect(done.map((s) => s.id)).toEqual(["g", "h"]);
		expect(sidebarChats([finishing, busy], null).map((s) => s.id)).toEqual(["h"]);
	});
});

describe("endsAtLabel", () => {
	const now = Date.parse("2026-12-19T10:00:00Z");
	it("says how long until a chat marked done ends", () => {
		expect(endsAtLabel("2026-12-19T22:00:00Z", now)).toBe("in 12 h");
		expect(endsAtLabel("2026-12-19T21:40:00Z", now)).toBe("in 11 h 40 min");
		expect(endsAtLabel("2026-12-19T10:05:00Z", now)).toBe("in 5 min");
		expect(endsAtLabel("2026-12-19T09:00:00Z", now)).toBe("within a minute");
		expect(endsAtLabel("garbage", now)).toBe("within a minute");
	});
});
