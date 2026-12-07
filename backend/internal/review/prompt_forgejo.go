package review

// forgejo: this file is fork-only. reviewSubmitExamples (prompt.go) tells the
// reviewer to post with gh, which cannot reach a Forgejo instance. For a
// queue of Forgejo PRs this rewrites those examples to `ao review
// post-forgejo` (cli/review_forgejo.go), which takes the same review JSON
// wrapped with the PR's URL, and adds how to read the PR with
// `ao review view-forgejo` instead of `gh pr view`.

import (
	"strings"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

// These mirror the literals in reviewSubmitExamples; prompt_forgejo_test.go
// fails if a Forgejo prompt still names gh, so a change upstream is noticed.
const (
	githubReviewPost     = "gh api --method POST repos/{owner}/{repo}/pulls/{number}/reviews --input - --jq '.id'"
	githubReviewPostAO   = "ao review post-github"
	githubReviewEnvelope = `{"endpoint":"repos/{owner}/{repo}/pulls/{number}/reviews","review":`
	reviewPayload        = `{"event":"COMMENT","commit_id":"<head-commit-from-queue>","body":"<summary>","comments":[{"path":"<file>","line":<n>,"side":"RIGHT","body":"<finding>"}]}`
	forgejoReviewPayload = `{"pr":"<PR URL from the queue>","review":` + reviewPayload + `}`
	// Codex posts through the run guard with its run ID (upstream #9826);
	// post-forgejo applies the same guard.
	githubCodexReviewEnvelope = `{"runId":"<run-id>","endpoint":"repos/{owner}/{repo}/pulls/{number}/reviews","review":`
	githubCodexOnlyRule       = githubReviewPostAO + " for step 1, never gh api directly"
	forgejoCodexReviewPayload = `{"pr":"<PR URL from the queue>","review":` + reviewPayload + `,"runId":"<run-id>"}`
)

// forgejoMixedCodexNotes extend forgejoMixedNotes for Codex, whose posts go
// through the run guard.
const forgejoMixedCodexNotes = `For a Forgejo PR also add that task's run ID, {"pr": "<PR URL>", "review": {...}, "runId": "<run-id>"}, and pass --session with the worker session shown above, as for GitHub.`

// forgejoReviewNotes tell the reviewer how a Forgejo PR differs.
const forgejoReviewNotes = "These pull requests are on Forgejo, which gh cannot reach: do not run gh for them. " +
	"Read a PR's metadata with `" + ports.ReviewViewForgejoCommand + " <PR URL from the queue>`; it prints JSON with baseRef, baseSha, headRef, headSha and mergeBase, " +
	"so compare with `git diff <mergeBase>...<head-commit-from-queue>`. " +
	"In step 1, `" + ports.ReviewPostForgejoCommand + "` takes the review JSON wrapped with the PR's URL, " +
	`{"pr": "<PR URL from the queue>", "review": {...}}, and prints the Forgejo review id. ` +
	`An inline comment's "line" is a line number in the new file (side RIGHT) or, for a deleted line, in the old file (side LEFT). ` +
	"Where the steps above say GitHub, read Forgejo."

// forgejoKiroNotes replace the view-forgejo advice for Kiro, whose shell
// allows only git inspection and the two report pipelines.
const forgejoKiroNotes = "These pull requests are on Forgejo, which gh cannot reach. " +
	"Diff against the PR's target branch with three dots, `diff --no-ext-diff --no-textconv origin/<target branch>...<head-commit-from-queue>`, which compares from their merge base; " +
	"the target is usually the repository's default branch. " +
	"In step 1, `" + ports.ReviewPostForgejoCommand + "` takes the review JSON wrapped with the PR's URL, " +
	`{"pr": "<PR URL from the queue>", "review": {...}}, and prints the Forgejo review id. ` +
	`An inline comment's "line" is a line number in the new file (side RIGHT) or, for a deleted line, in the old file (side LEFT). ` +
	"Where the steps above say GitHub, read Forgejo."

// forgejoMixedNotes cover a queue with both GitHub and Forgejo PRs, which
// keeps the GitHub examples.
const forgejoMixedNotes = "Some queued pull requests are on Forgejo (their URLs end in /pulls/<number>), which gh cannot reach. " +
	"For those, read the PR with `" + ports.ReviewViewForgejoCommand + " <PR URL>` instead of gh (its mergeBase is the base to diff from), " +
	"and in step 1 pipe the review JSON wrapped as " + `{"pr": "<PR URL>", "review": {...}}` + " into `" + ports.ReviewPostForgejoCommand + "` instead of the gh command; it prints the Forgejo review id."

// forgejoReviewExamples adapts the step 1 command and the rules for the
// Forgejo PRs in the queue; a queue without any is returned unchanged.
func forgejoReviewExamples(spec LaunchSpec, post, rules string) (string, string) {
	forgejo, total := 0, 0
	for _, raw := range queuedPRURLs(spec) {
		total++
		if ref, err := domain.ParseChangeRequestURL(raw); err == nil && ref.Provider == domain.ForgejoProvider {
			forgejo++
		}
	}
	switch {
	case forgejo == 0:
		return post, rules
	case forgejo < total:
		if spec.Harness == domain.ReviewerCodex {
			return post, rules + "\n\n" + forgejoMixedNotes + " " + forgejoMixedCodexNotes
		}
		return post, rules + "\n\n" + forgejoMixedNotes
	}
	// OpenCode 2 names the endpoint in an envelope; post-forgejo takes the PR URL.
	rules = strings.ReplaceAll(rules, githubReviewEnvelope+reviewPayload+"}", reviewPayload)
	rules = strings.ReplaceAll(rules, githubCodexOnlyRule, ports.ReviewPostForgejoCommand+" for step 1, never gh")
	post = strings.NewReplacer(githubReviewPost, ports.ReviewPostForgejoCommand, githubReviewPostAO, ports.ReviewPostForgejoCommand).Replace(post)
	if codex := githubCodexReviewEnvelope + reviewPayload + "}"; strings.Contains(post, codex) {
		// Keeps --session: post-forgejo checks the run like post-github.
		post = strings.ReplaceAll(post, codex, forgejoCodexReviewPayload)
	} else {
		post = strings.ReplaceAll(post, reviewPayload, forgejoReviewPayload)
	}
	rules = strings.ReplaceAll(rules, reviewPayload, forgejoReviewPayload)
	if spec.Harness == domain.ReviewerKiro {
		return post, rules + "\n\n" + forgejoKiroNotes
	}
	return post, rules + "\n\n" + forgejoReviewNotes
}

func queuedPRURLs(spec LaunchSpec) []string {
	if len(spec.ReviewQueue) <= 1 {
		return []string{spec.PRURL}
	}
	urls := make([]string, 0, len(spec.ReviewQueue))
	for _, task := range spec.ReviewQueue {
		urls = append(urls, task.PRURL)
	}
	return urls
}
