import { describe, expect, it } from "vitest";
import type { SessionView } from "../../shared/bridge";
import { chatsFor, isPlainChat, parseAppMode } from "./app-mode";

function session(id: string, kind: string | null): SessionView {
	return {
		id,
		projectId: kind === "chat" ? "" : "local:app",
		displayName: "",
		mode: "chat",
		harness: "claude-code",
		status: "idle",
		displayStatus: "Idle",
		activity: { state: "idle", lastActivityAt: "" },
		isTerminated: false,
		createdAt: "",
		updatedAt: "",
		...(kind ? { workspace: { kind, state: "ready" } } : {}),
	};
}

describe("parseAppMode", () => {
	it("defaults to code", () => {
		expect(parseAppMode(null)).toBe("code");
		expect(parseAppMode("bogus")).toBe("code");
		expect(parseAppMode("chat")).toBe("chat");
		expect(parseAppMode("bots")).toBe("bots");
	});
});

describe("chatsFor", () => {
	const sessions = [session("local:app-1", "worktree"), session("local:chat-1", "chat"), session("local:old-1", null), session("srv:chat-1", "chat")];

	it("tells plain chats by their workspace", () => {
		expect(sessions.map(isPlainChat)).toEqual([false, true, false, true]);
	});

	it("never mixes the modes' chats, and keeps their order", () => {
		expect(chatsFor("code", sessions).map((s) => s.id)).toEqual(["local:app-1", "local:old-1"]);
		expect(chatsFor("chat", sessions).map((s) => s.id)).toEqual(["local:chat-1", "srv:chat-1"]);
		expect(chatsFor("bots", sessions)).toEqual([]);
	});
});
