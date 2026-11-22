package scm

// forgejo: fork-only test. Forgejo has no terminal reconciliation pass, so a
// tracked open PR absent from an incremental listing must still get the
// DefaultPRMaxAge refresh. Otherwise a conflict caused by a push to the base
// branch, which does not touch the PR itself, would never be observed.

import (
	"context"
	"fmt"
	"strings"
	"testing"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

var forgejoTestRepo = ports.SCMRepo{Provider: domain.ForgejoProvider, Host: "codeberg.org", Owner: "o", Name: "r", Repo: "o/r"}

// forgejoFakeProvider is fakeProvider with Codeberg remotes parsed as Forgejo.
type forgejoFakeProvider struct{ *fakeProvider }

func (p forgejoFakeProvider) ParseRepository(remote string) (ports.SCMRepo, bool) {
	if strings.TrimSuffix(strings.TrimSpace(remote), ".git") == "https://codeberg.org/o/r" {
		return forgejoTestRepo, true
	}
	return ports.SCMRepo{}, false
}

func forgejoTestObs(num int) ports.SCMObservation {
	o := testObs(num)
	o.Provider, o.Host = domain.ForgejoProvider, "codeberg.org"
	o.PR.URL = fmt.Sprintf("https://codeberg.org/o/r/pulls/%d", num)
	return o
}

func forgejoKnownPR(num int) domain.PullRequest {
	obs := forgejoTestObs(num)
	pr, _, _, _, _ := domainFromObservation("p-1", domain.SessionRecord{AutoInjectReview: true}, obs, domain.PullRequest{}, persistenceOptions{}, time.Unix(1, 0).UTC())
	pr.ReviewObservedAt = time.Unix(2, 0).UTC()
	pr.MetadataHash = metadataSemanticHash(obs)
	pr.CIHash = ciSemanticHash(obs.CI)
	pr.ReviewHash = reviewSemanticHash(obs.Review)
	return pr
}

func TestPollRefreshesUnlistedForgejoPRAfterMaxAge(t *testing.T) {
	store := testStoreWithSession()
	store.projects["p"] = domain.ProjectRecord{ID: "p", RepoOriginURL: "https://codeberg.org/o/r.git"}
	store.prs["p-1"] = []domain.PullRequest{forgejoKnownPR(1), forgejoKnownPR(2)}
	listed := func(nums ...int) []ports.SCMPRObservation {
		var out []ports.SCMPRObservation
		for _, n := range nums {
			out = append(out, ports.SCMPRObservation{Number: n, State: "open", SourceBranch: "feat", HeadRepo: "o/r", Author: "alice"})
		}
		return out
	}
	fake := &fakeProvider{
		identity:     ports.SCMIdentity{Login: "alice", Human: true},
		repoGuards:   map[string]ports.SCMGuardResult{prKey(forgejoTestRepo, 0): {ETag: "repo1"}},
		openPRs:      map[string][]ports.SCMPRObservation{prKey(forgejoTestRepo, 0): listed(1, 2)},
		observations: map[string]ports.SCMObservation{prKey(forgejoTestRepo, 1): forgejoTestObs(1), prKey(forgejoTestRepo, 2): forgejoTestObs(2)},
	}
	now := time.Unix(1000, 0).UTC()
	clock := now
	obs := New(forgejoFakeProvider{fake}, store, &fakeLifecycle{}, Config{Clock: func() time.Time { return clock }, Tick: time.Hour, Logger: quietSlog(), CacheMax: 128, ScopedIdentityResolver: fake})

	poll := func(at time.Time, etag string, nums ...int) map[int]bool {
		t.Helper()
		fake.mu.Lock()
		fake.repoGuards[prKey(forgejoTestRepo, 0)] = ports.SCMGuardResult{ETag: etag}
		fake.openPRs[prKey(forgejoTestRepo, 0)] = listed(nums...)
		fake.fetchBatches = nil
		fake.mu.Unlock()
		clock = at
		if err := obs.Poll(context.Background()); err != nil {
			t.Fatal(err)
		}
		return fetchedNumbers(fake.fetchBatches)
	}

	if got := poll(now, "repo1", 1, 2); !got[1] || !got[2] {
		t.Fatalf("first poll fetched %v, want both PRs", got)
	}
	// Only PR 2 was updated; PR 1 was fetched a minute ago and is left alone.
	if got := poll(now.Add(time.Minute), "repo2", 2); got[1] {
		t.Fatalf("PR 1 refetched before DefaultPRMaxAge: %v", got)
	}
	// PR 1 is still absent from the listing, but its snapshot is now older
	// than DefaultPRMaxAge, so it is refreshed anyway.
	if got := poll(now.Add(DefaultPRMaxAge+2*time.Minute), "repo3", 2); !got[1] {
		t.Fatalf("unlisted Forgejo PR not refreshed after DefaultPRMaxAge: fetched %v", got)
	}
}
