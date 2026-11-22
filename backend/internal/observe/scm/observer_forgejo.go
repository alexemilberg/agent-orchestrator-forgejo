package scm

// forgejo: this file is fork-only.

import "github.com/aoagents/agent-orchestrator/backend/internal/domain"

// forgejoPollsThreads reports a tracked Forgejo PR. Resolving a conversation
// in Forgejo's web UI changes neither the PR's updated_at nor its review
// decision, the signals that otherwise trigger a review-thread refresh, and
// Forgejo has no API to resolve one from AO. So every Forgejo PR gets the
// periodic thread poll (reviewInterval) a PR with changes requested gets,
// and a resolution shows without any other change to the PR. The adapter
// keeps the poll cheap: while a PR's reviews are unchanged and none of its
// threads is open, it answers from its last result after one listing call.
func forgejoPollsThreads(local domain.PullRequest) bool {
	return local.Provider == domain.ForgejoProvider
}
