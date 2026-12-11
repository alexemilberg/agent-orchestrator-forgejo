import { describe, expect, it } from "vitest";
import type { SessionView } from "../../shared/bridge";
import { sidebarChats, splitEnded } from "./ended-chats";

function chat(id: string, isTerminated: boolean): SessionView {
	return {
		id,
		projectId: "app",
		displayName: "",
		mode: "chat",
		harness: "claude-code",
		status: isTerminated ? "terminated" : "idle",
		displayStatus: isTerminated ? "Terminated" : "Idle",
		activity: { state: isTerminated ? "exited" : "idle", lastActivityAt: "" },
		isTerminated,
		createdAt: "",
		updatedAt: "",
		branch: `orchestrator/${id}`,
	};
}

const chats = [chat("a", false), chat("b", true), chat("c", false), chat("d", true)];

describe("sidebarChats", () => {
	it("hides ended chats", () => {
		expect(sidebarChats(chats, null).map((s) => s.id)).toEqual(["a", "c"]);
	});

	it("keeps the ended chat on screen, in its place", () => {
		expect(sidebarChats(chats, "b").map((s) => s.id)).toEqual(["a", "b", "c"]);
	});
});

describe("splitEnded", () => {
	it("splits open from ended, keeping the order", () => {
		const { open, ended } = splitEnded(chats);
		expect(open.map((s) => s.id)).toEqual(["a", "c"]);
		expect(ended.map((s) => s.id)).toEqual(["b", "d"]);
	});
});
