package lifecycle

// forgejo: fork-only tests for the review-done notice on a Forgejo PR.

import (
	"strings"
	"testing"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
)

const forgejoDonePR = "https://codeberg.org/o/r/pulls/7"

func TestReviewDoneNoticeFindsThePostedForgejoReview(t *testing.T) {
	m, st, _ := newNoticeManager(t)
	ended := time.Now()
	m.clock = func() time.Time { return ended }
	run := doneRun("run", domain.ReviewRunCompleted, domain.VerdictChangesRequested, "31", "summary")
	run.PRURL, run.EndedAt = forgejoDonePR, &ended
	reviewURL := forgejoDonePR + "#issuecomment-40"
	st.reviews[forgejoDonePR] = []domain.PullRequestReview{
		{ID: "review:30", URL: forgejoDonePR + "#issuecomment-38"},
		{ID: "review:31", URL: reviewURL},
	}
	st.comments[forgejoDonePR] = []domain.PullRequestComment{{ReviewID: "31"}, {ReviewID: "31"}, {ReviewID: "30"}}

	msg, ready, err := m.reviewDoneMessage(ctx, run)
	if err != nil || !ready {
		t.Fatalf("reviewDoneMessage = %q, %v, %v", msg, ready, err)
	}
	assertContains(t, msg, "Review: "+reviewURL, "Inline comments observed: 2")
	if strings.Contains(msg, "unknown") {
		t.Errorf("observed review reported as unknown:\n%s", msg)
	}
}

func TestIsForgejoReviewSummary(t *testing.T) {
	for _, tc := range []struct {
		summary, review string
		want            bool
	}{
		{"review:31", "31", true},
		{"review:31", "3", false},
		{"31", "31", false},
		{"review:", "", false},
		{"approval:alice", "alice", false},
	} {
		if got := isForgejoReviewSummary(tc.summary, tc.review); got != tc.want {
			t.Errorf("isForgejoReviewSummary(%q, %q) = %v, want %v", tc.summary, tc.review, got, tc.want)
		}
	}
}
