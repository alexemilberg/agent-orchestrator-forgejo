// forgejo: fork-only tests for the desktop app's Forgejo/Gitea display rules.

import { describe, expect, it } from "vitest";
import type { SessionPRSummary } from "../hooks/useSessionScmSummary";
import { appI18n } from "../i18n";
import { trackerIssueLink, type PullRequestFacts, type WorkspaceSession } from "../types/workspace";
import { forgeName, forgejoOrigin, isForgejoPRUrl, openOnForgeKey, prLinkLabelKey } from "./forgejo";
import { noPRDetails, prCardPresentation, prRepositoryFromUrl, samePRUrl, sessionPRDisplaySummaries } from "./pr-display";

const forgejoURL = "https://codeberg.org/acme/repo/pulls/7";

const summary = (overrides: Partial<SessionPRSummary> = {}): SessionPRSummary => ({
	...noPRDetails(),
	url: forgejoURL,
	htmlUrl: forgejoURL,
	number: 7,
	title: "Fix dashboard",
	state: "open",
	provider: "forgejo",
	repo: "acme/repo",
	author: "ada",
	sourceBranch: "fix/dashboard",
	targetBranch: "main",
	headSha: "abc123",
	additions: 10,
	deletions: 3,
	changedFiles: 2,
	ci: { autoInjectCI: true, state: "passing", failingChecks: [], checks: [] },
	review: { decision: "approved", hasUnresolvedHumanComments: false, unresolvedBy: [] },
	mergeability: { state: "mergeable", reasons: [], prUrl: forgejoURL },
	updatedAt: "2026-06-15T00:00:00Z",
	observedAt: "2026-06-15T00:00:00Z",
	ciObservedAt: "2026-06-15T00:00:00Z",
	reviewObservedAt: "2026-06-15T00:00:00Z",
	...overrides,
});

const fact = (url: string, number = 7): PullRequestFacts => ({
	url,
	number,
	state: "open",
	ci: "passing",
	review: "approved",
	mergeability: "mergeable",
	reviewComments: false,
	updatedAt: "2026-06-15T00:00:00Z",
});

const sessionWith = (prs: PullRequestFacts[]): WorkspaceSession => ({
	id: "sess-1",
	workspaceId: "ws-1",
	workspaceName: "repo",
	title: "fix-bug",
	provider: "claude-code",
	branch: "feat/x",
	status: "working",
	updatedAt: "2026-01-01T00:00:00Z",
	prs,
});

describe("Forgejo pull request URLs", () => {
	it.each([
		[forgejoURL, true],
		["http://localhost:3300/aoadmin/demo/pulls/5/files", true],
		["https://github.com/acme/repo/pull/7", false],
		["https://github.com/acme/repo/pulls", false],
		["https://gitlab.com/acme/repo/-/merge_requests/7", false],
		["not a url", false],
	])("recognizes %s as Forgejo: %s", (url, expected) => {
		expect(isForgejoPRUrl(url)).toBe(expected);
	});

	it("treats variants of one Forgejo PR as the same PR", () => {
		expect(samePRUrl(forgejoURL, `${forgejoURL}/files?style=split#issuecomment-3`)).toBe(true);
		expect(samePRUrl(forgejoURL, "https://codeberg.org/other/repo/pulls/7")).toBe(false);
	});

	it("keeps same-numbered Forgejo PRs from different repositories apart", () => {
		const other = "https://codeberg.org/other/repo/pulls/7";
		const shown = sessionPRDisplaySummaries(sessionWith([fact(forgejoURL), fact(other)]));
		expect(shown.map((pr) => pr.url).sort()).toEqual([forgejoURL, other].sort());
	});

	it("labels a not-yet-observed Forgejo PR as Forgejo, not GitHub", () => {
		const [pr] = sessionPRDisplaySummaries(sessionWith([fact(forgejoURL)]));
		expect(pr?.provider).toBe("forgejo");
	});

	it("reads the repository from a Forgejo PR URL", () => {
		expect(prRepositoryFromUrl(forgejoURL)).toBe("acme/repo");
	});
});

describe("Forgejo labels", () => {
	it("names Forgejo when a pull request is blocked", () => {
		const presentation = prCardPresentation(
			summary({ mergeability: { state: "blocked", reasons: ["blocked_by_provider"], prUrl: forgejoURL } }),
		);
		expect(presentation.primary.detail).toBe("Forgejo currently reports this pull request can't be merged.");
	});

	it.each([
		["forgejo", "Forgejo", "Open on Forgejo"],
		["gitlab", "GitLab", "Open on GitLab"],
		["github", "GitHub", "Open on GitHub"],
		[undefined, "GitHub", "Open on GitHub"],
	])("names provider %s", (provider, name, openOn) => {
		expect(forgeName(provider)).toBe(name);
		expect(appI18n.t(openOnForgeKey(provider))).toBe(openOn);
	});

	it.each([
		["forgejo", "Open on Forgejo"],
		// Upstream's PR tab says "Open on GitHub" for GitLab too; the fork leaves that alone.
		["gitlab", "Open on GitHub"],
		["github", "Open on GitHub"],
	])("labels the PR tab's link for provider %s", (provider, label) => {
		expect(appI18n.t(prLinkLabelKey(provider))).toBe(label);
	});
});

describe("Forgejo tracker issues", () => {
	it.each([
		["forgejo:acme/app#12@codeberg.org", "https://codeberg.org/acme/app/issues/12"],
		["forgejo:aoadmin/demo#1@localhost:3300", "http://localhost:3300/aoadmin/demo/issues/1"],
		["forgejo:o/r#3@127.0.0.1:3000", "http://127.0.0.1:3000/o/r/issues/3"],
		["forgejo:o/r#3@[::1]:3000", "http://[::1]:3000/o/r/issues/3"],
		["forgejo:o/r#3@git.example.com:8443", "https://git.example.com:8443/o/r/issues/3"],
	])("links intake id %s", (issueId, url) => {
		expect(trackerIssueLink(issueId)).toEqual({ number: Number(url.split("/").pop()), repo: url.split("/").slice(3, 5).join("/"), url, intake: true });
	});

	it.each([
		"forgejo:acme/app#12",
		"forgejo:group/sub/app#12@codeberg.org",
		"forgejo:acme/app#0@codeberg.org",
		"forgejo:acme/app#12@codeberg.org/evil",
	])("leaves malformed intake id %s unlinked", (issueId) => {
		expect(trackerIssueLink(issueId)).toBeUndefined();
	});

	it.each([
		["acme/app#4", "https://git.example.com/acme/app.git", "https://git.example.com/acme/app/issues/4"],
		["https://git.example.com/acme/app/issues/4", "https://git.example.com/acme/app.git", "https://git.example.com/acme/app/issues/4"],
		["acme/app#4", "http://localhost:3300/acme/app.git", "http://localhost:3300/acme/app/issues/4"],
		["group/sub/app#4", "https://git.example.com/acme/app.git", undefined],
		["https://git.example.com/acme/app/-/issues/4", "https://git.example.com/acme/app.git", undefined],
		// The SSH port says nothing about where the web UI listens.
		["acme/app#4", "ssh://git@git.example.com:2222/acme/app.git", undefined],
	])("resolves %s on a Forgejo project %s", (issueId, repository, url) => {
		expect(trackerIssueLink(issueId, repository, "forgejo")?.url).toBe(url);
	});

	it("uses https except for loopback hosts", () => {
		expect(forgejoOrigin("codeberg.org")).toBe("https://codeberg.org");
		expect(forgejoOrigin("localhost")).toBe("http://localhost");
		expect(forgejoOrigin("LOCALHOST:3000")).toBe("http://LOCALHOST:3000");
	});
});
