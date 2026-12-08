import { describe, expect, it } from "vitest";
import { chatWindowBounds, chatWindowQuery, validateChatWindowTarget, windowRoute } from "./chat-window";

describe("validateChatWindowTarget", () => {
	it("accepts a project and session id", () => {
		expect(validateChatWindowTarget({ projectId: "web site", sessionId: "web-3" })).toEqual({ projectId: "web site", sessionId: "web-3" });
	});

	it("drops extra fields", () => {
		expect(validateChatWindowTarget({ projectId: "p", sessionId: "s", url: "https://example.com" })).toEqual({ projectId: "p", sessionId: "s" });
	});

	it.each([
		null,
		"p/s",
		[],
		{},
		{ projectId: "p" },
		{ projectId: "", sessionId: "s" },
		{ projectId: "p", sessionId: 3 },
		{ projectId: "p", sessionId: "s\n" },
		{ projectId: "p".repeat(257), sessionId: "s" },
	])("refuses %j", (raw) => {
		expect(validateChatWindowTarget(raw)).toBeNull();
	});
});

describe("windowRoute", () => {
	it("round-trips a chat target through the query", () => {
		const target = { projectId: "agent orchestrator&co", sessionId: "ao-12" };
		const search = `?${new URLSearchParams(chatWindowQuery(target))}`;
		expect(windowRoute(search)).toEqual({ kind: "chat", ...target });
	});

	it("is the main app without a chat route", () => {
		expect(windowRoute("")).toEqual({ kind: "main" });
		expect(windowRoute("?daemon=failed")).toEqual({ kind: "main" });
		expect(windowRoute("?window=chat&project=p")).toEqual({ kind: "main" });
		expect(windowRoute("?window=other&project=p&session=s")).toEqual({ kind: "main" });
	});

	it("keeps other parameters out of the way", () => {
		expect(windowRoute("?daemon=ready&window=chat&project=p&session=s")).toEqual({ kind: "chat", projectId: "p", sessionId: "s" });
	});
});

describe("chatWindowBounds", () => {
	it("centres the window on the screen area", () => {
		expect(chatWindowBounds({ x: 1920, y: 0, width: 1920, height: 1040 })).toEqual({ x: 2430, y: 160, width: 900, height: 720 });
	});

	it("shrinks to fit a small screen", () => {
		expect(chatWindowBounds({ x: 0, y: 0, width: 800, height: 600 })).toEqual({ x: 0, y: 0, width: 800, height: 600 });
	});
});
