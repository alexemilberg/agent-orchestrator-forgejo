package forgejo

import (
	"slices"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

// threadMemoTTL bounds how long a PR's thread observation is reused: after
// it, FetchReviewThreads reads every review's comments again anyway.
const threadMemoTTL = 30 * time.Minute

// threadMemoEntry is a PR's last review-thread observation and the
// fingerprint of what it was built from.
//
// AO polls Forgejo PRs' threads periodically because resolving a
// conversation in Forgejo's UI changes neither the PR nor its reviews list;
// only the comments' resolver does. Reading every review's comments on each
// poll would cost one request per review, so the memo is reused while the
// fingerprint is unchanged and no thread is open: then a resolve cannot
// have happened, and a new comment, review or edit to the PR changes the
// fingerprint. With an open thread every poll reads the comments again,
// which is where a resolution shows.
type threadMemoEntry struct {
	fingerprint string
	obs         ports.SCMReviewObservation
}

func (m threadMemoEntry) reusable(fingerprint string) bool {
	if m.fingerprint != fingerprint || m.obs.Partial {
		return false
	}
	for _, thread := range m.obs.Threads {
		if !thread.Resolved {
			return false
		}
	}
	return true
}

// threadsFingerprint hashes what a thread observation depends on, apart from
// the comments themselves: the PR's update time and requested reviewers, and
// the reviews list (state, comment counts, dismissal, update times).
func threadsFingerprint(pr *apiPullRequest, reviews []apiReview) string {
	return hashJSON(struct {
		UpdatedAt *time.Time
		Requested []apiUser
		Reviews   []apiReview
	}{pr.UpdatedAt, pr.RequestedReviewers, reviews})
}

// cloneReviewObservation copies obs's slices, so a caller changing the
// returned observation cannot change the memo.
func cloneReviewObservation(obs ports.SCMReviewObservation) ports.SCMReviewObservation {
	out := obs
	out.Reviews = slices.Clone(obs.Reviews)
	out.Threads = slices.Clone(obs.Threads)
	for i := range out.Threads {
		out.Threads[i].Comments = slices.Clone(obs.Threads[i].Comments)
	}
	return out
}
