import { describe, expect, it } from "vitest";
import { CHAT_TAB, NO_TABS, closeTab, diffTabKey, fileName, openCommit, openDiff, scopeLabel, selectTab } from "./chat-tabs";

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

	it("shows another file, or another scope of it, in the same tab", () => {
		const other = openDiff(openDiff(NO_TABS, a), b);
		expect(other).toEqual(openDiff(NO_TABS, b));
		const git = { ...b, uncommitted: true };
		expect(openDiff(other, git)).toEqual(openDiff(NO_TABS, git));
	});

	it("keeps the diff tab's place, and the commit, when the file changes", () => {
		const both = openCommit(openDiff(NO_TABS, a), { sha: "0123456789", subject: "feat: x" });
		const next = openDiff(both, b);
		expect(next.tabs).toEqual([{ ...b, key: diffTabKey(b.display) }, both.tabs[1]]);
		expect(next.active).toBe(diffTabKey(b.display));
	});

	it("opens a commit once, beside the files' diffs", () => {
		const commit = { sha: "0123456789", subject: "feat: x" };
		const both = openCommit(openDiff(NO_TABS, a), commit);
		expect(both.tabs[1]).toMatchObject({ commit });
		expect(both.active).toBe(both.tabs[1]!.key);
		expect(openCommit(selectTab(both, CHAT_TAB), commit)).toEqual(both);
		expect(closeTab(both, both.active)).toEqual(openDiff(NO_TABS, a));
	});

	it("shows another commit in the same tab, leaving the file's diff", () => {
		const both = openDiff(openCommit(NO_TABS, { sha: "0123456789", subject: "feat: x" }), a);
		const commit = { sha: "abcdef0123", subject: "fix: y" };
		const next = openCommit(both, commit);
		expect(next.tabs).toEqual([{ key: next.active, commit }, both.tabs[1]]);
	});

	it("closing the selected tab selects its left neighbour, or the chat", () => {
		const two = openCommit(openDiff(NO_TABS, a), { sha: "0123456789", subject: "feat: x" });
		const keyA = diffTabKey("src/a.rs", "t1");
		const keyB = two.active;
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
