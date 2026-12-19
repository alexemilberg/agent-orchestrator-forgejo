import { describe, expect, it } from "vitest";
import type { SessionView } from "../../shared/bridge";
import { parseSidebarLayout, PROJECT_HUES, projectHues, recentChats, stripeStatus } from "./recent-chats";

function chat(id: string, projectId: string, lastActivityAt: string, status = "idle"): SessionView {
	return {
		id,
		projectId,
		displayName: "",
		mode: "chat",
		harness: "claude-code",
		status,
		displayStatus: status,
		activity: { state: "idle", lastActivityAt },
		isTerminated: status === "terminated",
		createdAt: "",
		updatedAt: "",
	};
}

describe("recentChats", () => {
	it("keeps one daemon's order across its projects", () => {
		const sessions = [chat("a", "local:x", "2026-12-01T00:00:00Z"), chat("b", "local:y", "2026-12-05T00:00:00Z"), chat("c", "local:x", "")];
		expect(recentChats(sessions, null).map((s) => s.id)).toEqual(["a", "b", "c"]);
	});

	it("hides ended and done chats but for the one on screen", () => {
		const sessions = [chat("a", "local:x", ""), chat("b", "local:x", "", "terminated"), chat("c", "local:y", "", "done")];
		expect(recentChats(sessions, null).map((s) => s.id)).toEqual(["a"]);
		expect(recentChats(sessions, "c").map((s) => s.id)).toEqual(["a", "c"]);
	});

	it("interleaves several daemons by last activity, keeping each one's order", () => {
		const sessions = [
			chat("l1", "local:x", "2026-12-10T00:00:00Z"),
			chat("l2", "local:x", "2026-12-02T00:00:00Z"),
			chat("r1", "srv:y", "2026-12-12T00:00:00Z"),
			chat("r2", "srv:y", "2026-12-05T00:00:00Z"),
		];
		expect(recentChats(sessions, null).map((s) => s.id)).toEqual(["r1", "l1", "r2", "l2"]);
	});
});

describe("stripeStatus", () => {
	const s = (status: string, extra: Partial<SessionView> = {}) => ({ ...chat("a", "local:x", "", status), ...extra });
	it("marks what needs noticing and leaves a quiet chat bare", () => {
		expect(stripeStatus(s("working"), false)).toBe("working");
		expect(stripeStatus(s("needs_input"), false)).toBe("asking");
		expect(stripeStatus(s("idle"), true)).toBe("ready");
		expect(stripeStatus(s("idle"), false)).toBeNull();
	});

	it("keeps a failure red after it is seen, and greys done and ended chats", () => {
		expect(stripeStatus(s("idle", { lastTurnError: "boom" }), false)).toBe("failed");
		expect(stripeStatus(s("exited"), false)).toBe("failed");
		expect(stripeStatus(s("done"), false)).toBe("settled");
		expect(stripeStatus(s("terminated"), true)).toBe("settled");
	});
});

describe("projectHues", () => {
	it("gives each project its own hue, the non-status ones first, until they run out", () => {
		const hues = projectHues(["local:a", "local:b", "srv:c"]);
		expect([...hues.values()]).toEqual(["magenta", "cyan", "blue"]);
		const many = projectHues(Array.from({ length: PROJECT_HUES.length + 1 }, (_, i) => `local:${i}`));
		expect(many.get(`local:${PROJECT_HUES.length}`)).toBe(PROJECT_HUES[0]);
	});
});

describe("parseSidebarLayout", () => {
	it("defaults to the project tree", () => {
		expect(parseSidebarLayout(null)).toBe("projects");
		expect(parseSidebarLayout("bogus")).toBe("projects");
		expect(parseSidebarLayout("recent")).toBe("recent");
	});
});
