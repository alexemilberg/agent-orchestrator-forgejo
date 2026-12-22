import { describe, expect, it } from "vitest";
import { baseLabel, gitErrorText, uncommittedEdits } from "./workspace-git";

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

	it("turns a file's change into one edit", () => {
		expect(uncommittedEdits({ path: "a" })).toEqual([]);
		expect(uncommittedEdits({ path: "a", status: "untracked", newText: "x" })[0]).toMatchObject({ status: "added", newText: "x" });
		expect(uncommittedEdits({ path: "a", status: "deleted", oldText: "x" })[0]).toMatchObject({ status: "deleted" });
		expect(uncommittedEdits({ path: "a", status: "renamed", oldText: "x", newText: "x" })[0]).toMatchObject({ status: "modified" });
		expect(uncommittedEdits({ path: "a", status: "modified", omitted: true })[0]).toMatchObject({ status: "modified", omitted: true });
	});
});
