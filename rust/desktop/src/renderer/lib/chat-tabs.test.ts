import { describe, expect, it } from "vitest";
import { CHAT_TAB, NO_TABS, closeTab, diffTabKey, fileName, isAmbiguous, openCommit, openDiff, scopeLabel, selectTab } from "./chat-tabs";

const a = { path: "/w/src/a.rs", display: "src/a.rs", turnId: "t1", turnNumber: 1 };
const b = { path: "src/b.rs", display: "src/b.rs" };

describe("chat tabs", () => {
	it("opens a diff once and selects it again", () => {
		const one = openDiff(NO_TABS, a);
		expect(one.tabs.map((t) => t.key)).toEqual([diffTabKey("src/a.rs", "t1")]);
		expect(one.active).toBe(diffTabKey("src/a.rs", "t1"));
		const back = selectTab(one, CHAT_TAB);
		expect(openDiff(back, a)).toEqual(one);
	});

	it("keeps a turn's diff apart from the whole chat's", () => {
		const both = openDiff(openDiff(NO_TABS, a), { ...a, turnId: undefined, turnNumber: undefined });
		expect(both.tabs).toHaveLength(2);
		expect(openDiff(both, { ...b, display: a.display, uncommitted: true }).tabs).toHaveLength(3);
	});

	it("opens a commit once, beside the files' diffs", () => {
		const commit = { sha: "0123456789", subject: "feat: x" };
		const both = openCommit(openDiff(NO_TABS, a), commit);
		expect(both.tabs[1]).toMatchObject({ commit });
		expect(both.active).toBe(both.tabs[1]!.key);
		expect(openCommit(selectTab(both, CHAT_TAB), commit)).toEqual(both);
		expect(closeTab(both, both.active)).toEqual(openDiff(NO_TABS, a));
	});

	it("tells apart files of the same name", () => {
		const one = openCommit(openDiff(NO_TABS, a), { sha: "0123456789", subject: "a.rs" });
		const tab = { ...a, key: diffTabKey(a.display, a.turnId) };
		expect(isAmbiguous(one, tab)).toBe(false);
		expect(isAmbiguous(openDiff(one, { path: "lib/a.rs", display: "lib/a.rs" }), tab)).toBe(true);
	});

	it("closing the selected tab selects its left neighbour, or the chat", () => {
		const two = openDiff(openDiff(NO_TABS, a), b);
		const keyA = diffTabKey("src/a.rs", "t1");
		const keyB = diffTabKey("src/b.rs");
		expect(closeTab(two, keyB)).toEqual({ tabs: [two.tabs[0]], active: keyA });
		expect(closeTab(selectTab(two, keyA), keyA)).toEqual({ tabs: [two.tabs[1]], active: CHAT_TAB });
		expect(closeTab(closeTab(two, keyB), keyA)).toEqual({ tabs: [], active: CHAT_TAB });
		// Closing another tab leaves the selection alone.
		expect(closeTab(two, keyA).active).toBe(keyB);
	});

	it("ignores unknown tabs", () => {
		expect(selectTab(NO_TABS, "nope")).toBe(NO_TABS);
		expect(closeTab(NO_TABS, "nope")).toBe(NO_TABS);
	});

	it("labels", () => {
		expect(fileName("src/a.rs")).toBe("a.rs");
		expect(fileName("README.md")).toBe("README.md");
		expect(scopeLabel({ turnId: "t", turnNumber: 3 })).toBe("turn 3");
		expect(scopeLabel({})).toBe("all turns");
		expect(scopeLabel({ uncommitted: true })).toBe("uncommitted");
	});
});
