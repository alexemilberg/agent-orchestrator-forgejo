import { describe, expect, it } from "vitest";
import { addIdea, closeIdea, ideaBody, ideaTitle, joinIdea, laneOf, markStarted, moveIdea, parseIdeas, removeIdea, reopenIdea, updateIdea, type Idea } from "./ideas";

const idea = (id: string, extra: Partial<Idea> = {}): Idea => ({ id, text: id, projectId: null, createdAt: "2026-12-19T00:00:00Z", ...extra });
const ids = (list: readonly Idea[]) => list.map((i) => i.id);

describe("ideas", () => {
	it("titles an idea by its first non-empty line, the rest is its body", () => {
		expect(ideaTitle("\n  Fix the login  \nIt fails on Safari\n\nand Edge")).toBe("Fix the login");
		expect(ideaBody("\n  Fix the login  \nIt fails on Safari\n\nand Edge")).toBe("It fails on Safari\n\nand Edge");
		expect(ideaBody("Only a title")).toBe("");
	});

	it("joins a title and description so they split back the same", () => {
		const text = joinIdea("  Fix the login ", "\nIt fails on Safari\n\nand Edge\n");
		expect(text).toBe("Fix the login\n\nIt fails on Safari\n\nand Edge");
		expect(ideaTitle(text)).toBe("Fix the login");
		expect(ideaBody(text)).toBe("It fails on Safari\n\nand Edge");
		expect(joinIdea("Only a title", "  ")).toBe("Only a title");
	});

	it("puts new ideas on top and edits or removes them by id", () => {
		let list = addIdea([idea("a")], idea("b"));
		expect(ids(list)).toEqual(["b", "a"]);
		list = updateIdea(list, "a", { text: "changed", projectId: "local:p1" });
		expect(list[1]).toMatchObject({ text: "changed", projectId: "local:p1" });
		expect(ids(removeIdea(list, "b"))).toEqual(["a"]);
	});

	it("moves an idea in front of another, or to the end", () => {
		const list = [idea("a"), idea("b"), idea("c")];
		expect(ids(moveIdea(list, "c", "a"))).toEqual(["c", "a", "b"]);
		expect(ids(moveIdea(list, "a", "c"))).toEqual(["b", "a", "c"]);
		expect(ids(moveIdea(list, "a", null))).toEqual(["b", "c", "a"]);
		expect(ids(moveIdea(list, "b", "b"))).toEqual(["a", "b", "c"]);
		expect(ids(moveIdea(list, "x", "a"))).toEqual(["a", "b", "c"]);
	});

	it("moves a started idea to the top of Started with its chat", () => {
		const list = markStarted([idea("a"), idea("b")], "b", "local:p1", "local:s1", "2026-12-19T01:00:00Z");
		expect(ids(list)).toEqual(["b", "a"]);
		expect(list[0]).toMatchObject({ projectId: "local:p1", sessionId: "local:s1", startedAt: "2026-12-19T01:00:00Z" });
		expect(laneOf(list[0])).toBe("started");
		expect(laneOf(list[1])).toBe("ideas");
	});

	it("closes an idea as done or won't do, and reopens it to where it came from", () => {
		let list = closeIdea([idea("a"), idea("b", { sessionId: "local:s" })], "b", "done", "t1");
		expect(ids(list)).toEqual(["b", "a"]);
		expect(laneOf(list[0])).toBe("done");
		list = closeIdea(list, "a", "wont_do", "t2");
		expect(laneOf(list[0])).toBe("wont_do");
		expect(list[0]).toMatchObject({ closed: "wont_do", closedAt: "t2" });
		list = reopenIdea(list, "b");
		expect(laneOf(list[1])).toBe("started");
		expect(list[1].closedAt).toBeUndefined();
		expect(laneOf(reopenIdea(list, "a")[0])).toBe("ideas");
	});

	it("starting a closed idea opens it again", () => {
		const list = markStarted([idea("a", { closed: "wont_do", closedAt: "t" })], "a", "local:p", "local:s", "u");
		expect(laneOf(list[0])).toBe("started");
		expect(list[0].closed).toBeUndefined();
	});

	it("reads only well-formed stored ideas", () => {
		expect(parseIdeas(null)).toEqual([]);
		expect(parseIdeas("not json")).toEqual([]);
		expect(parseIdeas('{"id":"a"}')).toEqual([]);
		const stored = JSON.stringify([
			{ id: "a", text: "x", createdAt: "t", projectId: 3 },
			{ id: "b", text: "y", createdAt: "t", projectId: "local:p", sessionId: "local:s", startedAt: "u" },
			{ id: "c", createdAt: "t" },
			null,
		]);
		expect(parseIdeas(stored)).toEqual([
			{ id: "a", text: "x", createdAt: "t", projectId: null },
			{ id: "b", text: "y", createdAt: "t", projectId: "local:p", sessionId: "local:s", startedAt: "u" },
		]);
	});
});
