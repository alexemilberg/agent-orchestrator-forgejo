package forgejo

import (
	"context"
	"errors"
	"net/http"
	"strings"
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

const reviewFixture = `{"id": 31, "body": "summary", "state": "COMMENT", "commit_id": "` + liveHead + `",
  "html_url": "BASE/old/app/pulls/7#issuecomment-40", "user": {"login": "aoadmin"}}`

func TestPostReviewConvertsTheDraft(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	rec := &recorder{}
	fake.handle("/repos/old/app/pulls/7/reviews", func(w http.ResponseWriter, r *http.Request) {
		rec.record(r)
		w.WriteHeader(http.StatusOK)
		writeFixture(w, r, reviewFixture)
	})
	got, err := p.PostReview(context.Background(), ref(repo, 7), ReviewDraft{
		CommitID: liveHead,
		Body:     "summary",
		Comments: []ReviewDraftComment{
			{Path: "main.go", Line: 12, Side: "RIGHT", Body: "[P1] new line"},
			{Path: "old.go", Line: 4, Side: "left", Body: "[P2] deleted line"},
			{Path: "x.go", Line: 1, Body: "[P2] no side means the new file"},
		},
	})
	if err != nil {
		t.Fatalf("PostReview: %v", err)
	}
	if got.ID != 31 || got.URL != "http://"+repo.Host+"/old/app/pulls/7#issuecomment-40" {
		t.Errorf("PostReview = %+v", got)
	}
	req := rec.only(t)
	if req.Method != http.MethodPost || req.Auth != "token secret" {
		t.Errorf("request = %+v", req)
	}
	if req.Body["event"] != "COMMENT" || req.Body["commit_id"] != liveHead || req.Body["body"] != "summary" {
		t.Errorf("review body = %+v", req.Body)
	}
	comments, _ := req.Body["comments"].([]any)
	want := []map[string]any{
		{"path": "main.go", "new_position": float64(12), "old_position": float64(0), "body": "[P1] new line"},
		{"path": "old.go", "new_position": float64(0), "old_position": float64(4), "body": "[P2] deleted line"},
		{"path": "x.go", "new_position": float64(1), "old_position": float64(0), "body": "[P2] no side means the new file"},
	}
	if len(comments) != len(want) {
		t.Fatalf("comments = %+v", comments)
	}
	for i, c := range comments {
		cm, _ := c.(map[string]any)
		for k, v := range want[i] {
			if cm[k] != v {
				t.Errorf("comment %d %s = %v, want %v", i, k, cm[k], v)
			}
		}
	}
}

func TestPostReviewSendsAnEmptyCommentList(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	rec := &recorder{}
	fake.handle("/repos/old/app/pulls/7/reviews", func(w http.ResponseWriter, r *http.Request) {
		rec.record(r)
		writeFixture(w, r, reviewFixture)
	})
	if _, err := p.PostReview(context.Background(), ref(repo, 7), ReviewDraft{CommitID: liveHead, Body: "approved"}); err != nil {
		t.Fatalf("PostReview: %v", err)
	}
	if comments, ok := rec.only(t).Body["comments"].([]any); !ok || len(comments) != 0 {
		t.Errorf("comments = %#v, want []", rec.only(t).Body["comments"])
	}
}

func TestPostReviewValidatesBeforeCalling(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	for name, draft := range map[string]ReviewDraft{
		"short sha":  {CommitID: "42c4fa4", Body: "b"},
		"no body":    {CommitID: liveHead, Body: "  "},
		"no path":    {CommitID: liveHead, Body: "b", Comments: []ReviewDraftComment{{Line: 1, Body: "x"}}},
		"zero line":  {CommitID: liveHead, Body: "b", Comments: []ReviewDraftComment{{Path: "a", Body: "x"}}},
		"empty body": {CommitID: liveHead, Body: "b", Comments: []ReviewDraftComment{{Path: "a", Line: 1}}},
		"bad side":   {CommitID: liveHead, Body: "b", Comments: []ReviewDraftComment{{Path: "a", Line: 1, Side: "BOTH", Body: "x"}}},
	} {
		if _, err := p.PostReview(context.Background(), ref(repo, 7), draft); err == nil {
			t.Errorf("%s: PostReview accepted %+v", name, draft)
		}
	}
	if n := fake.count("/repos/old/app/pulls/7/reviews"); n != 0 {
		t.Errorf("made %d requests for invalid drafts", n)
	}
}

func TestPostReviewMapsStatuses(t *testing.T) {
	for status, want := range map[int]error{
		http.StatusNotFound:            ports.ErrSCMNotFound,
		http.StatusForbidden:           ports.ErrSCMForbidden,
		http.StatusUnprocessableEntity: ports.ErrSCMRejected,
	} {
		p, fake, _, repo := newObserverFixture(t)
		fake.handle("/repos/old/app/pulls/7/reviews", func(w http.ResponseWriter, _ *http.Request) {
			writeStatus(w, status, `{"message":"nope"}`)
		})
		_, err := p.PostReview(context.Background(), ref(repo, 7), ReviewDraft{CommitID: liveHead, Body: "b"})
		if !errors.Is(err, want) {
			t.Errorf("status %d: err = %v, want %v", status, err, want)
		}
	}
}

func TestViewPullRequest(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	fake.json("/repos/old/app/pulls/7", prFixture)
	got, err := p.ViewPullRequest(context.Background(), ref(repo, 7))
	if err != nil {
		t.Fatalf("ViewPullRequest: %v", err)
	}
	want := PullRequestView{
		Number: 7, URL: "http://" + repo.Host + "/new/app/pulls/7", Title: "Add feature", State: "open", Author: "alice",
		BaseRef: "main", BaseSHA: "basesha", HeadRef: "feat", HeadSHA: "headsha", MergeBase: "mergebase",
	}
	if got != want {
		t.Errorf("ViewPullRequest = %+v, want %+v", got, want)
	}
}

func TestPullRequestRef(t *testing.T) {
	p, _, _, repo := newObserverFixture(t)
	restore := domain.SetForgejoHostsForTest([]string{"http://" + repo.Host, "codeberg.org"})
	t.Cleanup(restore)

	got, err := p.PullRequestRef("http://" + repo.Host + "/old/app/pulls/7")
	if err != nil {
		t.Fatalf("PullRequestRef: %v", err)
	}
	if got.Repo != repo || got.Number != 7 || got.URL != "http://"+repo.Host+"/old/app/pulls/7" {
		t.Errorf("PullRequestRef = %+v, want repo %+v #7", got, repo)
	}
	for _, raw := range []string{
		"https://github.com/old/app/pull/7",
		"http://" + repo.Host + "/old/app/pull/7",
		"http://" + repo.Host + "/old/app/issues/7",
		"http://" + repo.Host + "/old/app/pulls/7?x=1",
		// Listed for the domain, but not one of this provider's hosts.
		"https://codeberg.org/old/app/pulls/7",
		"https://unlisted.example/old/app/pulls/7",
	} {
		if _, err := p.PullRequestRef(raw); err == nil || !strings.Contains(err.Error(), "forgejo scm:") {
			t.Errorf("PullRequestRef(%q) err = %v, want a refusal", raw, err)
		}
	}
}
