package scm

// forgejo: fork-only test for the marked condition in needsReviewRefresh.

import (
	"testing"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
)

func TestForgejoThreadsArePolledLikeChangesRequested(t *testing.T) {
	now := time.Unix(10_000, 0).UTC()
	obs := New(&fakeProvider{}, testStoreWithSession(), &fakeLifecycle{}, Config{Clock: func() time.Time { return now }, Tick: time.Hour, Logger: quietSlog(), CacheMax: 128})

	pr := func(provider string) domain.PullRequest {
		return domain.PullRequest{
			Provider:         provider,
			Review:           domain.ReviewRequired,
			ReviewHash:       "h",
			ReviewObservedAt: now.Add(-time.Hour),
		}
	}
	for _, tc := range []struct {
		name     string
		pr       domain.PullRequest
		lastPoll time.Duration // 0: never polled
		want     bool
	}{
		{"forgejo, interval elapsed", pr(domain.ForgejoProvider), DefaultReviewInterval + time.Second, true},
		{"forgejo, never polled", pr(domain.ForgejoProvider), 0, true},
		{"forgejo, polled recently", pr(domain.ForgejoProvider), time.Minute, false},
		{"github, interval elapsed", pr("github"), DefaultReviewInterval + time.Second, false},
		{"gitlab, interval elapsed", pr("gitlab"), DefaultReviewInterval + time.Second, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			key := tc.name
			if tc.lastPoll > 0 {
				obs.Cache.LastReviewPollAt[key] = now.Add(-tc.lastPoll)
			}
			// No fresh observation, an unchanged decision and no provider
			// update: before the fork's rule, nothing here asked for a refresh.
			if got := obs.needsReviewRefresh(key, tc.pr, string(domain.ReviewRequired), false, time.Time{}, now); got != tc.want {
				t.Errorf("needsReviewRefresh = %v, want %v", got, tc.want)
			}
		})
	}
}
