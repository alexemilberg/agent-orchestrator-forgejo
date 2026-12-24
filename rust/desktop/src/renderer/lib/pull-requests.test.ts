import { describe, expect, it } from "vitest";
import type { PullRequest } from "../../shared/bridge";
import { pullFacts, pullNames, pullTone } from "./pull-requests";

function pull(changes: Partial<PullRequest> = {}): PullRequest {
	return {
		url: "https://github.com/acme/app/pull/7",
		provider: "github",
		host: "github.com",
		repo: "acme/app",
		number: 7,
		title: "feat: parse",
		state: "open",
		author: "ada",
		sourceBranch: "x",
		targetBranch: "main",
		additions: 1,
		deletions: 0,
		ci: { state: "unknown", checks: [] },
		review: { decision: "none" },
		mergeability: { state: "unknown" },
		updatedAt: "2026-12-22T00:00:00Z",
		source: "manual",
		observedAt: "2026-12-22T00:00:00Z",
		...changes,
	};
}

const labels = (changes: Partial<PullRequest>) => pullFacts(pull(changes)).map((f) => f.label);
const failing: PullRequest["ci"] = {
	state: "failing",
	checks: [
		{ name: "test", status: "failed" },
		{ name: "lint", status: "passed" },
	],
};

describe("pull requests", () => {
	it("names what stands between an open one and its merge", () => {
		expect(labels({})).toEqual(["Open"]);
		expect(labels({ ci: failing, review: { decision: "changes_requested" }, mergeability: { state: "conflicting" } })).toEqual([
			"Open",
			"Conflicts",
			"1 check failed",
			"Changes requested",
		]);
		expect(labels({ state: "draft", ci: { state: "pending", checks: [] } })).toEqual(["Draft", "Checks running"]);
	});

	it("says only how a finished one ended", () => {
		expect(labels({ state: "merged", ci: failing })).toEqual(["Merged"]);
		expect(labels({ state: "closed", ci: failing })).toEqual(["Closed"]);
	});

	it("colors the glyph by what most needs someone", () => {
		expect(pullTone(pull())).toBe("good");
		expect(pullTone(pull({ review: { decision: "review_required" } }))).toBe("caution");
		expect(pullTone(pull({ review: { decision: "review_required" }, ci: failing }))).toBe("bad");
		expect(pullTone(pull({ state: "draft" }))).toBe("neutral");
		expect(pullTone(pull({ state: "draft", ci: failing }))).toBe("bad");
		expect(pullTone(pull({ state: "merged", ci: failing }))).toBe("merged");
	});

	it("names the repository only when there are several", () => {
		expect(pullNames([pull(), pull({ number: 8 })])).toEqual(["#7", "#8"]);
		expect(pullNames([pull(), pull({ number: 8, repo: "acme/lib" })])).toEqual(["acme/app#7", "acme/lib#8"]);
	});
});
