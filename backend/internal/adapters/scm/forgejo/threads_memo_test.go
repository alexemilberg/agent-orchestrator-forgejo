package forgejo

import (
	"context"
	"net/http"
	"sync/atomic"
	"testing"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

// threadMemoFixture serves PR 7 with one review holding one thread whose
// root carries resolver (or null), switchable while the test runs.
func threadMemoFixture(t *testing.T) (fake *fakeForgejo, clock *fakeClock, fetch func() ports.SCMReviewObservation, resolve func(), addReview func()) {
	t.Helper()
	p, fake, clock, repo := newObserverFixture(t)
	fake.json("/repos/old/app/pulls/7", prFixture)
	var resolved, extraReview atomic.Bool
	fake.handle("/repos/old/app/pulls/7/reviews", func(w http.ResponseWriter, r *http.Request) {
		body := `[{"id": 2, "user": {"login": "dave"}, "state": "COMMENT", "comments_count": 1, "updated_at": "2026-11-22T10:00:00Z"}`
		if extraReview.Load() {
			body += `, {"id": 3, "user": {"login": "erin"}, "state": "COMMENT", "comments_count": 0}`
		}
		writeFixture(w, r, body+`]`)
	})
	fake.handle("/repos/old/app/pulls/7/reviews/2/comments", func(w http.ResponseWriter, r *http.Request) {
		resolver := "null"
		if resolved.Load() {
			resolver = `{"login": "dave"}`
		}
		writeFixture(w, r, `[{"id": 20, "body": "Why?", "user": {"login": "dave"}, "resolver": `+resolver+`,
		  "pull_request_review_id": 2, "path": "a.go", "position": 10, "original_position": 0}]`)
	})
	fetch = func() ports.SCMReviewObservation {
		t.Helper()
		clock.advance(2 * time.Minute) // the observer's review interval; past every per-cycle cache
		got, err := p.FetchReviewThreads(context.Background(), ref(repo, 7))
		if err != nil {
			t.Fatal(err)
		}
		if len(got.Threads) != 1 || len(got.Threads[0].Comments) != 1 {
			t.Fatalf("threads = %+v", got.Threads)
		}
		return got
	}
	return fake, clock, fetch, func() { resolved.Store(true) }, func() { extraReview.Store(true) }
}

func resolvedOn(fetch func() ports.SCMReviewObservation) func() bool {
	return func() bool { return fetch().Threads[0].Resolved }
}

func TestFetchReviewThreadsSeesAResolveWithoutAnyOtherChange(t *testing.T) {
	fake, _, fetch, resolve, _ := threadMemoFixture(t)
	poll := resolvedOn(fetch)
	if poll() {
		t.Fatal("thread resolved before anyone resolved it")
	}
	// Resolving in Forgejo's UI changes neither the PR nor its reviews list.
	resolve()
	if !poll() {
		t.Fatal("resolution not seen: an open thread's comments must be read on every poll")
	}
	if n := fake.count("/repos/old/app/pulls/7/reviews/2/comments"); n != 2 {
		t.Errorf("comments read %d times, want 2", n)
	}
}

func TestFetchReviewThreadsReusesSettledThreads(t *testing.T) {
	fake, clock, fetch, resolve, addReview := threadMemoFixture(t)
	poll := resolvedOn(fetch)
	resolve()
	for i := 0; i < 3; i++ {
		if !poll() {
			t.Fatal("resolved thread read as open")
		}
	}
	comments := func() int { return fake.count("/repos/old/app/pulls/7/reviews/2/comments") }
	if n := comments(); n != 1 {
		t.Fatalf("comments read %d times over 3 polls of an unchanged, fully resolved PR; want 1", n)
	}
	if n := fake.count("/repos/old/app/pulls/7/reviews"); n != 3 {
		t.Errorf("reviews listed %d times, want once per poll", n)
	}
	// A new review changes the fingerprint.
	addReview()
	poll()
	if n := comments(); n != 2 {
		t.Errorf("after a new review: comments read %d times, want 2", n)
	}
	// The memo expires, so a fully resolved PR is still re-read now and then.
	clock.advance(threadMemoTTL)
	poll()
	if n := comments(); n != 3 {
		t.Errorf("after the memo expired: comments read %d times, want 3", n)
	}
}

func TestFetchReviewThreadsMemoIsACopy(t *testing.T) {
	fake, _, fetch, resolve, _ := threadMemoFixture(t)
	resolve()
	fetch()
	got := fetch() // from the memo
	got.Threads[0].Resolved = false
	got.Threads[0].Comments[0].Body = "changed"
	again := fetch()
	if !again.Threads[0].Resolved || again.Threads[0].Comments[0].Body != "Why?" {
		t.Errorf("changing a returned observation changed the memo: %+v", again.Threads[0])
	}
	if n := fake.count("/repos/old/app/pulls/7/reviews/2/comments"); n != 1 {
		t.Errorf("comments read %d times, want 1 (later fetches from the memo)", n)
	}
}
