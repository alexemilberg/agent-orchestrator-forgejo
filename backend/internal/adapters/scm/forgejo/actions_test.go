package forgejo

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

const (
	liveHead  = "42c4fa450ebbfec3e978781fc1fe0509d62bca64"
	otherHead = "1111111111111111111111111111111111111111"
	mergeSHA  = "9f0c1e2d3b4a59687766554433221100ffeeddcc"
)

// recorder captures the requests a handler received.
type recorder struct {
	mu   sync.Mutex
	reqs []recordedRequest
}

type recordedRequest struct {
	Method      string
	ContentType string
	Auth        string
	Body        map[string]any
}

func (rec *recorder) record(r *http.Request) {
	raw, _ := io.ReadAll(r.Body)
	var body map[string]any
	_ = json.Unmarshal(raw, &body)
	rec.mu.Lock()
	defer rec.mu.Unlock()
	rec.reqs = append(rec.reqs, recordedRequest{Method: r.Method, ContentType: r.Header.Get("Content-Type"), Auth: r.Header.Get("Authorization"), Body: body})
}

func (rec *recorder) all() []recordedRequest {
	rec.mu.Lock()
	defer rec.mu.Unlock()
	return append([]recordedRequest(nil), rec.reqs...)
}

func (rec *recorder) only(t *testing.T) recordedRequest {
	t.Helper()
	reqs := rec.all()
	if len(reqs) != 1 {
		t.Fatalf("got %d requests, want 1: %+v", len(reqs), reqs)
	}
	return reqs[0]
}

func writeStatus(w http.ResponseWriter, status int, body string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_, _ = w.Write([]byte(body))
}

// prState is a PR detail with the fields the actions read.
func prState(state string, merged bool, head string, mergeCommit string) string {
	mc := "null"
	if mergeCommit != "" {
		mc = `"` + mergeCommit + `"`
	}
	m := "false"
	if merged {
		m = "true"
	}
	return `{"id": 4242, "number": 7, "state": "` + state + `", "merged": ` + m + `, "merge_commit_sha": ` + mc +
		`, "head": {"ref": "feat", "sha": "` + head + `"}, "base": {"ref": "main", "sha": "basesha"}}`
}

func TestMergePullRequestMethods(t *testing.T) {
	for method, do := range map[ports.SCMMergeMethod]string{
		ports.SCMMergeSquash: "squash",
		ports.SCMMergeMerge:  "merge",
		ports.SCMMergeRebase: "rebase",
	} {
		t.Run(string(method), func(t *testing.T) {
			p, fake, _, repo := newObserverFixture(t)
			rec := &recorder{}
			fake.handle("/repos/old/app/pulls/7/merge", func(w http.ResponseWriter, r *http.Request) {
				rec.record(r)
				w.WriteHeader(http.StatusOK) // Forgejo answers with an empty body
			})
			fake.json("/repos/old/app/pulls/7", prState("closed", true, liveHead, mergeSHA))

			got, err := p.MergePullRequest(context.Background(), ports.SCMMergeRequest{PR: ref(repo, 7), ExpectedHeadSHA: strings.ToUpper(liveHead), Method: method})
			if err != nil {
				t.Fatalf("MergePullRequest: %v", err)
			}
			if got.MergeCommitSHA != mergeSHA {
				t.Errorf("MergeCommitSHA = %q, want %q", got.MergeCommitSHA, mergeSHA)
			}
			req := rec.only(t)
			if req.Method != http.MethodPost || req.ContentType != "application/json" || req.Auth != "token secret" {
				t.Errorf("request = %+v", req)
			}
			if req.Body["Do"] != do || req.Body["head_commit_id"] != liveHead {
				t.Errorf("body = %v, want Do=%s head_commit_id=%s", req.Body, do, liveHead)
			}
		})
	}
}

func TestMergePullRequestErrors(t *testing.T) {
	for _, tc := range []struct {
		name     string
		status   int
		body     string
		liveHead string
		want     error
	}{
		{"stale head", http.StatusConflict, `{"message":"head out of date"}`, liveHead, ports.ErrSCMHeadChanged},
		{"conflict, head moved", http.StatusConflict, `{"Style":"merge"}`, otherHead, ports.ErrSCMHeadChanged},
		{"conflict, same head", http.StatusConflict, `{"Style":"merge"}`, liveHead, ports.ErrSCMNotMergeable},
		{"work in progress", http.StatusMethodNotAllowed, `{"message":"Work in progress PRs cannot be merged"}`, liveHead, ports.ErrSCMNotMergeable},
		{"unknown PR", http.StatusNotFound, `{"message":"GetPullRequestByIndex"}`, liveHead, ports.ErrSCMNotFound},
		{"no permission", http.StatusForbidden, `{"message":"forbidden"}`, liveHead, ports.ErrSCMForbidden},
		{"validation", http.StatusUnprocessableEntity, `{"message":"[Do]: In"}`, liveHead, ports.ErrSCMRejected},
	} {
		t.Run(tc.name, func(t *testing.T) {
			p, fake, _, repo := newObserverFixture(t)
			fake.handle("/repos/old/app/pulls/7/merge", func(w http.ResponseWriter, _ *http.Request) {
				writeStatus(w, tc.status, tc.body)
			})
			fake.json("/repos/old/app/pulls/7", prState("open", false, tc.liveHead, ""))
			_, err := p.MergePullRequest(context.Background(), ports.SCMMergeRequest{PR: ref(repo, 7), ExpectedHeadSHA: liveHead, Method: ports.SCMMergeSquash})
			if !errors.Is(err, tc.want) {
				t.Fatalf("err = %v, want %v", err, tc.want)
			}
		})
	}
}

func TestMergePullRequestValidatesBeforeCalling(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	for _, req := range []ports.SCMMergeRequest{
		{PR: ref(repo, 7), ExpectedHeadSHA: "abc", Method: ports.SCMMergeSquash},
		{PR: ref(repo, 7), ExpectedHeadSHA: liveHead, Method: "octopus"},
		{PR: ref(repo, 0), ExpectedHeadSHA: liveHead, Method: ports.SCMMergeSquash},
	} {
		if _, err := p.MergePullRequest(context.Background(), req); err == nil {
			t.Errorf("MergePullRequest(%+v) succeeded, want an error", req)
		}
	}
	if n := fake.count("/repos/old/app/pulls/7/merge"); n != 0 {
		t.Errorf("merge endpoint called %d times", n)
	}
}

func TestMergePullRequestSucceedsWhenTheReadBackFails(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	fake.handle("/repos/old/app/pulls/7/merge", func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(http.StatusOK) })
	fake.handle("/repos/old/app/pulls/7", func(w http.ResponseWriter, _ *http.Request) { writeStatus(w, http.StatusInternalServerError, `{}`) })
	got, err := p.MergePullRequest(context.Background(), ports.SCMMergeRequest{PR: ref(repo, 7), ExpectedHeadSHA: liveHead, Method: ports.SCMMergeMerge})
	if err != nil || got.MergeCommitSHA != "" {
		t.Fatalf("MergePullRequest = %+v, %v; want success without a commit", got, err)
	}
}

func TestMergePullRequestDropsTheCachedPR(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	fake.handle("/repos/old/app/pulls/7/merge", func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(http.StatusOK) })
	fake.json("/repos/old/app/pulls/7", prState("closed", true, liveHead, mergeSHA))
	key := prCacheKey(repo, 7)
	p.prCache.set(key, apiPullRequest{Number: 7, State: "open"})
	p.reviewCache.set(key, []apiReview{{ID: 1}})
	if _, err := p.MergePullRequest(context.Background(), ports.SCMMergeRequest{PR: ref(repo, 7), ExpectedHeadSHA: liveHead, Method: ports.SCMMergeSquash}); err != nil {
		t.Fatal(err)
	}
	if _, ok := p.prCache.get(key); ok {
		t.Error("PR detail still cached after the merge")
	}
	if _, ok := p.reviewCache.get(key); ok {
		t.Error("reviews still cached after the merge")
	}
}

const issueCommentFixture = `{"id": 13, "html_url": "BASE/new/app/pulls/7#issuecomment-13",
  "user": {"login": "aoadmin"}, "body": "top-level", "created_at": "2026-11-22T17:56:45Z"}`

func TestPostCommentTopLevel(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	rec := &recorder{}
	fake.handle("/repos/old/app/issues/7/comments", func(w http.ResponseWriter, r *http.Request) {
		rec.record(r)
		w.WriteHeader(http.StatusCreated)
		writeFixture(w, r, issueCommentFixture)
	})
	got, err := p.PostComment(context.Background(), ports.SCMCommentRequest{PR: ref(repo, 7), Body: "top-level"})
	if err != nil {
		t.Fatalf("PostComment: %v", err)
	}
	req := rec.only(t)
	if req.Method != http.MethodPost || req.Body["body"] != "top-level" {
		t.Errorf("request = %+v", req)
	}
	want := ports.SCMCommentResult{
		ID: "13", URL: "http://" + repo.Host + "/new/app/pulls/7#issuecomment-13", Author: "aoadmin", Body: "top-level",
		CreatedAt: time.Date(2026, 11, 22, 17, 56, 45, 0, time.UTC),
	}
	if !got.CreatedAt.Equal(want.CreatedAt) {
		t.Errorf("CreatedAt = %v, want %v", got.CreatedAt, want.CreatedAt)
	}
	got.CreatedAt = want.CreatedAt
	if got != want {
		t.Errorf("PostComment = %+v, want %+v", got, want)
	}
}

// threadFixtures serves two reviews: review 5 holds the thread rooted at
// comment 21 (notes.txt, new line 2), review 6 has no inline comments.
func threadFixtures(fake *fakeForgejo) {
	fake.json("/repos/old/app/pulls/7/reviews", `[
	  {"id": 5, "user": {"login": "rev"}, "state": "COMMENT", "comments_count": 2},
	  {"id": 6, "user": {"login": "rev"}, "state": "COMMENT", "comments_count": 0}
	]`)
	fake.json("/repos/old/app/pulls/7/reviews/5/comments", `[
	  {"id": 21, "body": "Root", "user": {"login": "rev"}, "pull_request_review_id": 5,
	   "path": "notes.txt", "position": 2, "original_position": 0},
	  {"id": 23, "body": "Earlier reply", "user": {"login": "aoadmin"}, "pull_request_review_id": 5,
	   "path": "notes.txt", "position": 2, "original_position": 0}
	]`)
}

func TestPostCommentRepliesInTheThreadsReview(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	threadFixtures(fake)
	rec := &recorder{}
	fake.handle("/repos/old/app/pulls/7/reviews/5/comments", func(w http.ResponseWriter, r *http.Request) {
		if r.Method == http.MethodGet {
			writeFixture(w, r, `[{"id": 21, "body": "Root", "user": {"login": "rev"}, "pull_request_review_id": 5,
			  "path": "notes.txt", "position": 2, "original_position": 0}]`)
			return
		}
		rec.record(r)
		writeFixture(w, r, `{"id": 24, "body": "Fixed", "user": {"login": "aoadmin"}, "pull_request_review_id": 5,
		  "path": "notes.txt", "position": 2, "html_url": "BASE/new/app/pulls/7#issuecomment-24",
		  "created_at": "2026-11-22T18:00:00Z"}`)
	})
	got, err := p.PostComment(context.Background(), ports.SCMCommentRequest{PR: ref(repo, 7), Body: "Fixed", ThreadID: "21"})
	if err != nil {
		t.Fatalf("PostComment: %v", err)
	}
	req := rec.only(t)
	if req.Method != http.MethodPost || req.Body["body"] != "Fixed" || req.Body["path"] != "notes.txt" ||
		req.Body["new_position"] != float64(2) || req.Body["old_position"] != float64(0) {
		t.Errorf("reply request = %+v", req)
	}
	if got.ID != "24" || got.Author != "aoadmin" || !strings.HasSuffix(got.URL, "#issuecomment-24") {
		t.Errorf("PostComment = %+v", got)
	}
	if n := fake.count("/repos/old/app/pulls/7/reviews/6/comments"); n != 0 {
		t.Errorf("fetched comments of a review without any (%d)", n)
	}
}

func TestPostCommentRejectsUnknownThreads(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	threadFixtures(fake)
	for _, id := range []string{"99", "review:5", "-1"} {
		_, err := p.PostComment(context.Background(), ports.SCMCommentRequest{PR: ref(repo, 7), Body: "x", ThreadID: id})
		if !errors.Is(err, ports.ErrSCMNotFound) {
			t.Errorf("thread %q: err = %v, want ErrSCMNotFound", id, err)
		}
	}
	if _, err := p.PostComment(context.Background(), ports.SCMCommentRequest{PR: ref(repo, 7), Body: "  "}); err == nil {
		t.Error("blank body accepted")
	}
}

func TestPostCommentMapsStatuses(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	fake.handle("/repos/old/app/issues/7/comments", func(w http.ResponseWriter, _ *http.Request) {
		writeStatus(w, http.StatusForbidden, `{"message":"user is blocked"}`)
	})
	_, err := p.PostComment(context.Background(), ports.SCMCommentRequest{PR: ref(repo, 7), Body: "x"})
	if !errors.Is(err, ports.ErrSCMForbidden) || !strings.Contains(err.Error(), "user is blocked") {
		t.Errorf("err = %v, want ErrSCMForbidden with Forgejo's message", err)
	}
	_, err = p.PostComment(context.Background(), ports.SCMCommentRequest{PR: ref(repo, 8), Body: "x"})
	if !errors.Is(err, ports.ErrSCMNotFound) {
		t.Errorf("unknown PR: err = %v, want ErrSCMNotFound", err)
	}
}

func TestRequestReview(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	rec := &recorder{}
	fake.handle("/repos/old/app/pulls/7/requested_reviewers", func(w http.ResponseWriter, r *http.Request) {
		rec.record(r)
		w.WriteHeader(http.StatusCreated)
		_, _ = w.Write([]byte(`[]`))
	})
	if err := p.RequestReview(context.Background(), ports.SCMReviewRequest{PR: ref(repo, 7), Reviewer: " @rev "}); err != nil {
		t.Fatalf("RequestReview: %v", err)
	}
	req := rec.only(t)
	reviewers, _ := req.Body["reviewers"].([]any)
	if req.Method != http.MethodPost || len(reviewers) != 1 || reviewers[0] != "rev" {
		t.Errorf("request = %+v", req)
	}
	if err := p.RequestReview(context.Background(), ports.SCMReviewRequest{PR: ref(repo, 7), Reviewer: "@"}); err == nil {
		t.Error("blank reviewer accepted")
	}
}

func TestRequestReviewMapsStatuses(t *testing.T) {
	for status, want := range map[int]error{
		http.StatusNotFound:            ports.ErrSCMNotFound, // also an unknown user
		http.StatusUnprocessableEntity: ports.ErrSCMRejected, // e.g. the PR's author
	} {
		p, fake, _, repo := newObserverFixture(t)
		fake.handle("/repos/old/app/pulls/7/requested_reviewers", func(w http.ResponseWriter, _ *http.Request) {
			writeStatus(w, status, `{"message":"no"}`)
		})
		if err := p.RequestReview(context.Background(), ports.SCMReviewRequest{PR: ref(repo, 7), Reviewer: "rev"}); !errors.Is(err, want) {
			t.Errorf("status %d: err = %v, want %v", status, err, want)
		}
	}
}

func TestChangePullRequestState(t *testing.T) {
	for _, tc := range []struct {
		action    ports.SCMPRStateAction
		wantState string
		reply     string
		want      error
	}{
		{ports.SCMPRClose, "closed", prState("closed", false, liveHead, ""), nil},
		{ports.SCMPRReopen, "open", prState("open", false, liveHead, ""), nil},
		{ports.SCMPRClose, "closed", prState("open", false, liveHead, ""), ports.ErrSCMRejected},       // ignored by Forgejo
		{ports.SCMPRReopen, "open", prState("closed", true, liveHead, mergeSHA), ports.ErrSCMRejected}, // merged
	} {
		p, fake, _, repo := newObserverFixture(t)
		rec := &recorder{}
		fake.handle("/repos/old/app/pulls/7", func(w http.ResponseWriter, r *http.Request) {
			rec.record(r)
			w.WriteHeader(http.StatusCreated)
			_, _ = w.Write([]byte(tc.reply))
		})
		err := p.ChangePullRequestState(context.Background(), ports.SCMPRStateRequest{PR: ref(repo, 7), Action: tc.action})
		if !errors.Is(err, tc.want) || (tc.want == nil && err != nil) {
			t.Errorf("%s with reply state: err = %v, want %v", tc.action, err, tc.want)
		}
		req := rec.only(t)
		if req.Method != http.MethodPatch || req.Body["state"] != tc.wantState || len(req.Body) != 1 {
			t.Errorf("%s: request = %+v", tc.action, req)
		}
	}
}

func TestDraftStateAndResolveAreUnsupportedWithAReason(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	for _, action := range []ports.SCMPRStateAction{ports.SCMPRReady, ports.SCMPRDraft} {
		err := p.ChangePullRequestState(context.Background(), ports.SCMPRStateRequest{PR: ref(repo, 7), Action: action})
		if !errors.Is(err, ports.ErrSCMUnsupported) || !strings.Contains(ports.SCMUnsupportedReason(err), "WIP:") {
			t.Errorf("%s: err = %v, want unsupported with the WIP reason", action, err)
		}
	}
	err := p.ResolveReviewThread(context.Background(), ports.SCMReviewResolveRequest{PR: ref(repo, 7), ThreadID: "21"})
	if !errors.Is(err, ports.ErrSCMUnsupported) || !strings.Contains(ports.SCMUnsupportedReason(err), "no API to resolve review conversations") {
		t.Errorf("ResolveReviewThread: err = %v, want unsupported with a reason", err)
	}
	if n := fake.count("/repos/old/app/pulls/7"); n != 0 {
		t.Errorf("unsupported actions made %d requests", n)
	}
}

func TestClientSendKeepsTheStatusOnErrors(t *testing.T) {
	c := newTestClient(t, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Content-Type") != "" {
			t.Errorf("Content-Type %q on a request without a body", r.Header.Get("Content-Type"))
		}
		writeStatus(w, http.StatusConflict, `{"message":"head out of date"}`)
	}), StaticTokenSource("tok"))
	resp, err := c.send(context.Background(), http.MethodPost, "/x", nil)
	if err == nil || resp.StatusCode != http.StatusConflict || !strings.Contains(err.Error(), "head out of date") {
		t.Fatalf("send = %+v, %v", resp, err)
	}
}
