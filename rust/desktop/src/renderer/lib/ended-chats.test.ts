import { describe, expect, it } from "vitest";
import type { SessionView } from "../../shared/bridge";
import { sidebarChats, splitChats } from "./ended-chats";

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
	it("splits open, done and ended, keeping the order", () => {
		const { open, done, ended } = splitChats(chats);
		expect(open.map((s) => s.id)).toEqual(["a", "c", "f"]);
		expect(done.map((s) => s.id)).toEqual(["e"]);
		expect(ended.map((s) => s.id)).toEqual(["b", "d"]);
	});
});
