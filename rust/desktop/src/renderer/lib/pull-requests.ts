import type { ApiErrorBody, PullRequest } from "../../shared/bridge";

/** Wording and state for the rail's pull requests, the same for every code host. */

export type PullTone = "bad" | "caution" | "running" | "good" | "merged" | "neutral";

export interface PullFact {
	label: string;
	tone: PullTone;
}

/** What is worth knowing about a pull request, as short facts: its state when that settles it, else its checks, review and conflicts. */
export function pullFacts(pr: PullRequest): PullFact[] {
	if (pr.state === "merged") return [{ label: "Merged", tone: "merged" }];
	if (pr.state === "closed") return [{ label: "Closed", tone: "neutral" }];
	const facts: PullFact[] = [{ label: pr.state === "draft" ? "Draft" : "Open", tone: "neutral" }];
	if (pr.mergeability.state === "conflicting") facts.push({ label: "Conflicts", tone: "bad" });
	const checks = checksFact(pr);
	if (checks) facts.push(checks);
	const { decision } = pr.review;
	if (decision === "changes_requested") facts.push({ label: "Changes requested", tone: "bad" });
	else if (decision === "review_required") facts.push({ label: "Needs review", tone: "caution" });
	else if (decision === "approved") facts.push({ label: "Approved", tone: "good" });
	return facts;
}

function checksFact({ ci }: PullRequest): PullFact | null {
	const count = (...statuses: string[]) => ci.checks.filter((c) => statuses.includes(c.status)).length;
	if (ci.state === "failing") {
		const failed = count("failed", "cancelled");
		return { label: failed === 1 ? "1 check failed" : `${failed} checks failed`, tone: "bad" };
	}
	if (ci.state === "pending") return { label: "Checks running", tone: "running" };
	if (ci.state === "passing") return { label: "Checks passed", tone: "good" };
	return null;
}

/** The glyph's one color: the fact that most needs someone. A draft stays quiet unless something is wrong. */
export function pullTone(pr: PullRequest): PullTone {
	const tones = pullFacts(pr).map((f) => f.tone);
	if (tones.includes("merged")) return "merged";
	if (tones.includes("bad")) return "bad";
	if (pr.state !== "open") return "neutral";
	return (["running", "caution"] as const).find((tone) => tones.includes(tone)) ?? "good";
}

/** `#12`, or `owner/name#12` when the chat's pull requests are in several repositories. */
export function pullNames(prs: PullRequest[]): string[] {
	const several = new Set(prs.map((pr) => `${pr.host}/${pr.repo}`)).size > 1;
	return prs.map((pr) => `${several ? pr.repo : ""}#${pr.number}`);
}

export function pullErrorText(error: ApiErrorBody): string {
	if (error.code === "ROUTE_NOT_FOUND") return "This chat's server runs an older orc that cannot show pull requests. Update it to see them.";
	return error.message;
}
