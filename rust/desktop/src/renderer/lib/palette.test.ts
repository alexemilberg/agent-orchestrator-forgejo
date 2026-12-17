import { describe, expect, it } from "vitest";
import type { ProjectSummary, SessionView } from "../../shared/bridge";
import { matchScore, paletteItems } from "./palette";

const project = (id: string, name: string, folderMissing = false) => ({ id, name, folderMissing }) as ProjectSummary;
const chat = (id: string, projectId: string, displayName: string, over: Partial<SessionView> = {}) =>
	({ id, projectId, displayName, isTerminated: false, createdAt: "2026-12-01T00:00:00Z", activity: { state: "idle", lastActivityAt: "" }, ...over }) as SessionView;
const title = (s: SessionView) => s.displayName;

describe("matchScore", () => {
	it("needs every word and ranks title hits above project or branch hits", () => {
		expect(matchScore("Fix login bug", ["web"], ["login"])).toBe(2);
		expect(matchScore("Fix login bug", ["web"], ["fix", "web"])).toBe(4);
		expect(matchScore("Fix login bug", ["web"], ["fix", "api"])).toBeNull();
	});
});

describe("paletteItems", () => {
	const projects = [project("a", "api"), project("w", "web"), project("x", "gone", true)];
	const sessions = [
		chat("1", "a", "Fix login bug"),
		chat("2", "w", "Login page polish", { activity: { state: "idle", lastActivityAt: "2026-12-10T00:00:00Z" } }),
		chat("3", "w", "Old login thing", { isTerminated: true }),
	];

	it("lists a new-chat row per project, current project first and skipping missing folders, then open chats", () => {
		const items = paletteItems("", projects, sessions, "w", title);
		expect(items.map((i) => (i.kind === "chat" ? i.session.id : `new:${i.project.id}`))).toEqual(["new:w", "new:a", "2", "1"]);
	});

	it("finds ended chats when searching, after open ones", () => {
		const items = paletteItems("login", projects, sessions, null, title);
		expect(items.filter((i) => i.kind === "chat").map((i) => i.kind === "chat" && i.session.id)).toEqual(["2", "1", "3"]);
	});

	it("leaves done chats out of recent chats, and finds them between open and ended ones", () => {
		const withDone = [...sessions, chat("4", "a", "Login done", { status: "done" })];
		const ids = (q: string) => paletteItems(q, projects, withDone, null, title).flatMap((i) => (i.kind === "chat" ? [i.session.id] : []));
		expect(ids("")).toEqual(["2", "1"]);
		expect(ids("login")).toEqual(["2", "1", "4", "3"]);
	});
});
