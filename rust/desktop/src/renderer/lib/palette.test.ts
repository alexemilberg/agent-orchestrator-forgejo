import { describe, expect, it } from "vitest";
import { filterEntries, keepActive, matchScore, pickerOrder, type PaletteEntry } from "./palette";

describe("matchScore", () => {
	it("needs every word and ranks label hits above keyword hits", () => {
		expect(matchScore("Fix login bug", ["web"], ["login"])).toBe(2);
		expect(matchScore("Fix login bug", ["web"], ["fix", "web"])).toBe(4);
		expect(matchScore("Fix login bug", ["web"], ["fix", "api"])).toBeNull();
	});

	it("does not match across two keywords", () => {
		expect(matchScore("Chat", ["web", "main"], ["b m"])).toBeNull();
		expect(matchScore("Chat", ["web", "main"], ["web", "main"])).toBe(2);
	});
});

describe("filterEntries", () => {
	const entries: PaletteEntry[] = [
		{ id: "act:settings", group: "actions", label: "Open settings" },
		{ id: "chat:done", group: "chat", label: "Mark chat as done", whenEmpty: true },
		{ id: "c1", group: "chats", label: "Fix login bug", keywords: ["api"], whenEmpty: true, recency: 1 },
		{ id: "c2", group: "chats", label: "Login page polish", keywords: ["web"], whenEmpty: true, recency: 2 },
		{ id: "c3", group: "chats", label: "Old login thing", tier: 2 },
		{ id: "p:web", group: "projects", label: "web" },
	];
	const ids = (q: string) => filterEntries(entries, q).map((e) => e.id);

	it("shows only the whenEmpty entries with nothing typed, in group order, newest chats first", () => {
		expect(ids("")).toEqual(["chat:done", "c2", "c1"]);
	});

	it("searches every group, chats first, putting lower tiers first", () => {
		expect(ids("login")).toEqual(["c2", "c1", "c3"]);
		expect(ids("web")).toEqual(["c2", "p:web"]);
		expect(ids("done")).toEqual(["chat:done"]);
		expect(ids("settings")).toEqual(["act:settings"]);
	});
});

describe("pickerOrder", () => {
	const p = (id: string, folderMissing = false) => ({ id, folderMissing });
	const ids = (list: { id: string }[]) => list.map((x) => x.id);
	it("lists the current project, then the last used, then the rest, without missing folders", () => {
		const projects = [p("a"), p("b"), p("gone", true), p("c"), p("d")];
		expect(ids(pickerOrder(projects, "c", "d"))).toEqual(["c", "d", "a", "b"]);
		expect(ids(pickerOrder(projects, null, "b"))).toEqual(["b", "a", "c", "d"]);
		expect(ids(pickerOrder(projects, "gone", null))).toEqual(["a", "b", "c", "d"]);
	});
});

describe("keepActive", () => {
	const list: PaletteEntry[] = [
		{ id: "a", group: "chats", label: "A" },
		{ id: "b", group: "chats", label: "B" },
	];
	it("keeps the highlighted entry when it is still listed, else falls back to the first", () => {
		expect(keepActive(list, "b")).toBe("b");
		expect(keepActive(list, "gone")).toBe("a");
		expect(keepActive([], "a")).toBeNull();
	});
});
