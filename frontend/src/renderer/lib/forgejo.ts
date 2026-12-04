// forgejo: this file is fork-only. It keeps the desktop app's Forgejo/Gitea
// display rules in one place, so upstream files only pick between providers.

import type { MessageKey } from "../i18n/messages";

/** The forges the daemon reports for pull requests and tracker issues. */
export type ForgeProvider = "github" | "gitlab" | "forgejo";

/** A Forgejo/Gitea pull request page: /owner/repo/pulls/N (GitHub's is /pull/N). */
const FORGEJO_PR_PATH = /^(\/[^/]+\/[^/]+)\/pulls\/(\d+)(?:\/.*)?$/;

/** Whether url is a Forgejo/Gitea pull request page. */
export function isForgejoPRUrl(url: string): boolean {
	try {
		return FORGEJO_PR_PATH.test(new URL(url).pathname);
	} catch {
		return false;
	}
}

/**
 * The canonical Forgejo/Gitea pull request URL (/owner/repo/pulls/N, no query
 * or fragment), or undefined when url is not a Forgejo pull request page.
 */
export function canonicalForgejoPRUrl(url: URL): string | undefined {
	const match = url.pathname.match(FORGEJO_PR_PATH);
	if (!match) return undefined;
	const canonical = new URL(url.href);
	canonical.pathname = `${match[1]}/pulls/${match[2]}`;
	canonical.search = "";
	canonical.hash = "";
	return canonical.toString();
}

/** The forge's name as people know it. */
export function forgeName(provider: string | undefined): string {
	if (provider === "gitlab") return "GitLab";
	if (provider === "forgejo") return "Forgejo";
	return "GitHub";
}

/** "Open on <forge>" for a link to a pull request or one of its comments. */
export function openOnForgeKey(provider: string | undefined): MessageKey {
	if (provider === "gitlab") return "inspector.review.openOnGitLab";
	if (provider === "forgejo") return "inspector.review.openOnForgejo";
	return "pr.comments.openOnProvider";
}

/**
 * The PR page and comment link label: "Open on Forgejo" for a Forgejo PR,
 * else upstream's label, which upstream keeps for GitLab PRs as well.
 */
export function prLinkLabelKey(provider: string | undefined): MessageKey {
	return provider === "forgejo" ? "inspector.review.openOnForgejo" : "pr.comments.openOnProvider";
}

/**
 * Tracker intake's id for a Forgejo issue (trackerintake.CanonicalIssueID):
 * "forgejo:owner/repo#12@host", where host is the instance's configured
 * authority (host, host:port or [::1]:port) and is always present.
 */
export const FORGEJO_ISSUE_ID = /^forgejo:([\w.-]+\/[\w.-]+)#([1-9]\d*)@((?:\[[0-9A-Fa-f:]+\]|[\w.-]+)(?::\d+)?)$/;

/**
 * The web origin of a Forgejo instance from its configured authority. The
 * daemon allows plain http only for loopback hosts (domain.ParseForgejoHostEntry),
 * which is what a local instance uses; every other instance is https.
 */
export function forgejoOrigin(authority: string): string {
	const hostname = authority.replace(/:\d+$/, "").toLowerCase();
	const loopback = hostname === "localhost" || hostname === "127.0.0.1" || hostname === "[::1]";
	return `${loopback ? "http" : "https"}://${authority}`;
}
