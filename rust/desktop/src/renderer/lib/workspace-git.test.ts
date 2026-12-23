import { describe, expect, it } from "vitest";
import { baseLabel, gitErrorText, fileChangeEdits, unchangedNote } from "./workspace-git";

describe("workspace git", () => {
	it("names the base", () => {
		const sha = "0123456789abcdef";
		expect(baseLabel({ ref: "refs/remotes/origin/main", sha })).toBe("origin/main");
		expect(baseLabel({ ref: "refs/heads/feat/x", sha })).toBe("feat/x");
		expect(baseLabel({ ref: "refs/remotes/origin/HEAD", sha })).toBe("the default branch");
		expect(baseLabel({ ref: sha, sha })).toBe("0123456");
		expect(baseLabel(undefined)).toBeNull();
	});

	it("explains a server without the endpoint", () => {
		expect(gitErrorText({ error: "not_found", code: "ROUTE_NOT_FOUND", message: "no such route" })).toContain("older orc");
		expect(gitErrorText({ error: "conflict", code: "WORKTREE_MISSING", message: "This chat has no worktree." })).toBe("This chat has no worktree.");
	});

	it("says why a changed file shows no lines", () => {
		const note = (change: Parameters<typeof fileChangeEdits>[0]) => unchangedNote(fileChangeEdits(change)[0]!);
		expect(note({ path: "a", status: "added", newText: "" })).toBe("The new file is empty.");
		expect(note({ path: "a", status: "deleted", oldText: "" })).toBe("The deleted file was empty.");
		expect(note({ path: "a", status: "modified", oldText: "x\r\n", newText: "x\n" })).toContain("line endings");
		expect(note({ path: "a", status: "renamed", oldText: "x", newText: "x" })).toContain("name or mode");
	});

	it("turns a file's change into one edit", () => {
		expect(fileChangeEdits({ path: "a" })).toEqual([]);
		expect(fileChangeEdits({ path: "a", status: "untracked", newText: "x" })[0]).toMatchObject({ status: "added", newText: "x" });
		expect(fileChangeEdits({ path: "a", status: "deleted", oldText: "x" })[0]).toMatchObject({ status: "deleted" });
		expect(fileChangeEdits({ path: "a", status: "renamed", oldText: "x", newText: "x" })[0]).toMatchObject({ status: "modified" });
		expect(fileChangeEdits({ path: "a", status: "modified", omitted: true })[0]).toMatchObject({ status: "modified", omitted: true });
	});
});
