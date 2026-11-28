package forgejo

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"sync"
	"testing"

	scmforgejo "github.com/aoagents/agent-orchestrator/backend/internal/adapters/scm/forgejo"
	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
)

// fakeInstance serves API paths from handlers and records each request.
type fakeInstance struct {
	mu       sync.Mutex
	routes   map[string]http.HandlerFunc
	requests []*http.Request
}

func (f *fakeInstance) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	f.mu.Lock()
	f.requests = append(f.requests, r)
	h := f.routes[r.URL.Path]
	f.mu.Unlock()
	if h == nil {
		w.WriteHeader(http.StatusNotFound)
		_, _ = w.Write([]byte(`{"message":"not found"}`))
		return
	}
	h(w, r)
}

func (f *fakeInstance) json(path, body string) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.routes["/api/v1"+path] = func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(strings.ReplaceAll(body, "BASE", "http://"+r.Host)))
	}
}

func (f *fakeInstance) last(path string) *http.Request {
	f.mu.Lock()
	defer f.mu.Unlock()
	for i := len(f.requests) - 1; i >= 0; i-- {
		if f.requests[i].URL.Path == "/api/v1"+path {
			return f.requests[i]
		}
	}
	return nil
}

// newFixture returns a tracker whose only instance is a loopback test server,
// and that instance's authority (the TrackerID Host).
func newFixture(t *testing.T) (*Tracker, *fakeInstance, string) {
	t.Helper()
	fake := &fakeInstance{routes: map[string]http.HandlerFunc{}}
	srv := httptest.NewServer(fake)
	t.Cleanup(srv.Close)
	hosts, rejected := domain.ParseForgejoHostEntries([]string{srv.URL})
	if len(rejected) > 0 {
		t.Fatal(rejected)
	}
	p := scmforgejo.NewProvider(scmforgejo.ProviderOptions{Hosts: hosts, Token: scmforgejo.StaticTokenSource("secret"), HTTPClient: srv.Client()})
	return New(p), fake, strings.TrimPrefix(srv.URL, "http://")
}

// issueJSON is an issue as Forgejo 14 returns it.
func issueJSON(n int, state string, labels, assignees []string, pr bool) string {
	quoted := func(items []string, key string) string {
		parts := make([]string, 0, len(items))
		for _, it := range items {
			parts = append(parts, fmt.Sprintf(`{"id": 1, %q: %q}`, key, it))
		}
		return "[" + strings.Join(parts, ",") + "]"
	}
	prField := "null"
	if pr {
		prField = `{"merged": false, "merged_at": null}`
	}
	return fmt.Sprintf(`{"id": %d, "url": "BASE/api/v1/repos/acme/app/issues/%d", "html_url": "BASE/acme/app/issues/%d",
	  "number": %d, "user": {"login": "rev"}, "title": "Issue %d", "body": "Body %d", "ref": "",
	  "labels": %s, "milestone": null, "assignee": null, "assignees": %s, "state": %q, "is_locked": false,
	  "comments": 0, "created_at": "2026-11-28T10:00:00Z", "updated_at": "2026-11-28T10:00:00Z", "closed_at": null,
	  "due_date": null, "pull_request": %s, "repository": {"id": 1, "name": "app", "owner": "acme", "full_name": "acme/app"}}`,
		1000+n, n, n, n, n, n, quoted(labels, "name"), quoted(assignees, "login"), state, prField)
}

func TestGet(t *testing.T) {
	tr, fake, host := newFixture(t)
	fake.json("/repos/acme/app/issues/7", issueJSON(7, "open", []string{"bug", "in-progress"}, []string{"alice"}, false))
	got, err := tr.Get(context.Background(), domain.TrackerID{Provider: domain.TrackerProviderForgejo, Native: "acme/app#7", Host: host})
	if err != nil {
		t.Fatalf("Get: %v", err)
	}
	want := domain.Issue{
		ID:        domain.TrackerID{Provider: domain.TrackerProviderForgejo, Native: "acme/app#7", Host: host},
		Title:     "Issue 7",
		Body:      "Body 7",
		State:     domain.IssueInProgress,
		URL:       "http://" + host + "/acme/app/issues/7",
		Labels:    []string{"bug", "in-progress"},
		Assignees: []string{"alice"},
	}
	if fmt.Sprint(got) != fmt.Sprint(want) {
		t.Errorf("Get = %+v\nwant %+v", got, want)
	}
	if auth := fake.last("/repos/acme/app/issues/7").Header.Get("Authorization"); auth != "token secret" {
		t.Errorf("Authorization = %q", auth)
	}
}

func TestGetRejectsBadIDsWithoutARequest(t *testing.T) {
	tr, fake, host := newFixture(t)
	for _, id := range []domain.TrackerID{
		{Provider: domain.TrackerProviderGitHub, Native: "acme/app#7", Host: host},
		{Provider: domain.TrackerProviderForgejo, Native: "acme/app", Host: host},
		{Provider: domain.TrackerProviderForgejo, Native: "acme/app#0", Host: host},
		{Provider: domain.TrackerProviderForgejo, Native: "group/sub/app#7", Host: host},
		{Provider: domain.TrackerProviderForgejo, Native: "acme/..#7", Host: host},
	} {
		if _, err := tr.Get(context.Background(), id); err == nil {
			t.Errorf("Get(%+v) succeeded", id)
		}
	}
	// No host, or a host that is not a listed instance: no request, no token.
	for _, h := range []string{"", "evil.example.com"} {
		_, err := tr.Get(context.Background(), domain.TrackerID{Provider: domain.TrackerProviderForgejo, Native: "acme/app#7", Host: h})
		if !errors.Is(err, scmforgejo.ErrHostNotAllowed) {
			t.Errorf("host %q: err = %v, want ErrHostNotAllowed", h, err)
		}
	}
	if n := len(fake.requests); n != 0 {
		t.Errorf("%d requests made", n)
	}
}

func TestGetMapsNotFound(t *testing.T) {
	tr, _, host := newFixture(t)
	_, err := tr.Get(context.Background(), domain.TrackerID{Provider: domain.TrackerProviderForgejo, Native: "acme/app#404", Host: host})
	if !errors.Is(err, scmforgejo.ErrNotFound) {
		t.Errorf("err = %v, want ErrNotFound", err)
	}
}

func TestMapState(t *testing.T) {
	for _, tc := range []struct {
		state  string
		labels []string
		want   domain.NormalizedIssueState
	}{
		{"open", nil, domain.IssueOpen},
		{"open", []string{"In-Progress"}, domain.IssueInProgress},
		{"open", []string{"in-progress", "in-review"}, domain.IssueInReview},
		{"closed", []string{"in-review"}, domain.IssueDone},
	} {
		if got := mapState(tc.state, tc.labels); got != tc.want {
			t.Errorf("mapState(%q, %v) = %q, want %q", tc.state, tc.labels, got, tc.want)
		}
	}
}

func TestListQueryAndPullRequestFilter(t *testing.T) {
	tr, fake, host := newFixture(t)
	fake.json("/repos/acme/app/issues", "["+strings.Join([]string{
		issueJSON(3, "open", nil, []string{"alice"}, false),
		issueJSON(2, "open", nil, []string{"alice"}, true), // a PR slipping through
		issueJSON(1, "open", []string{"bug"}, []string{"alice", "bob"}, false),
	}, ",")+"]")
	repo := domain.TrackerRepo{Provider: domain.TrackerProviderForgejo, Native: "acme/app", Host: host}
	got, err := tr.List(context.Background(), repo, domain.ListFilter{State: domain.ListOpen, Labels: []string{"bug", "ui"}, Assignee: "alice"})
	if err != nil {
		t.Fatalf("List: %v", err)
	}
	if len(got) != 2 || got[0].ID.Native != "acme/app#3" || got[1].ID.Native != "acme/app#1" || got[1].ID.Host != host {
		t.Fatalf("List = %+v", got)
	}
	q := fake.last("/repos/acme/app/issues").URL.Query()
	want := url.Values{"type": {"issues"}, "state": {"open"}, "labels": {"bug,ui"}, "assigned_by": {"alice"}, "limit": {"50"}}
	if q.Encode() != want.Encode() {
		t.Errorf("query = %s, want %s", q.Encode(), want.Encode())
	}
}

func TestListAssigneeRulesAreNotUsernames(t *testing.T) {
	tr, fake, host := newFixture(t)
	fake.json("/repos/acme/app/issues", "[]")
	repo := domain.TrackerRepo{Provider: domain.TrackerProviderForgejo, Native: "acme/app", Host: host}
	for _, assignee := range []string{"*", "none", "None", ""} {
		if _, err := tr.List(context.Background(), repo, domain.ListFilter{Assignee: assignee}); err != nil {
			t.Fatal(err)
		}
		q := fake.last("/repos/acme/app/issues").URL.Query()
		if q.Has("assigned_by") || q.Get("state") != "all" {
			t.Errorf("assignee %q: query = %s", assignee, q.Encode())
		}
	}
}

func TestListFollowsPagesAndStopsAtTheLimit(t *testing.T) {
	tr, fake, host := newFixture(t)
	pages := 0
	fake.mu.Lock()
	fake.routes["/api/v1/repos/acme/app/issues"] = func(w http.ResponseWriter, r *http.Request) {
		pages++
		page := r.URL.Query().Get("page")
		if page == "" {
			page = "1"
		}
		n := map[string]int{"1": 10, "2": 20, "3": 30}[page]
		next := map[string]string{"1": "2", "2": "3"}[page]
		if next != "" {
			u := *r.URL
			q := u.Query()
			q.Set("page", next)
			u.RawQuery = q.Encode()
			w.Header().Set("Link", fmt.Sprintf(`<http://%s%s>; rel="next"`, r.Host, u.RequestURI()))
		}
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(strings.ReplaceAll("["+issueJSON(n+1, "open", nil, nil, false)+","+issueJSON(n, "open", nil, nil, false)+"]", "BASE", "http://"+r.Host)))
	}
	fake.mu.Unlock()
	repo := domain.TrackerRepo{Provider: domain.TrackerProviderForgejo, Native: "acme/app", Host: host}

	all, err := tr.List(context.Background(), repo, domain.ListFilter{})
	if err != nil || len(all) != 6 || pages != 3 {
		t.Fatalf("List = %d issues over %d pages, err %v; want 6 over 3", len(all), pages, err)
	}
	pages = 0
	limited, err := tr.List(context.Background(), repo, domain.ListFilter{Limit: 3})
	if err != nil || len(limited) != 3 || pages != 2 {
		t.Fatalf("List(Limit 3) = %d issues over %d pages, err %v; want 3 over 2", len(limited), pages, err)
	}
}

func TestListRejectsOtherProvidersAndBadRepos(t *testing.T) {
	tr, _, host := newFixture(t)
	for _, repo := range []domain.TrackerRepo{
		{Provider: domain.TrackerProviderGitLab, Native: "acme/app", Host: host},
		{Provider: domain.TrackerProviderForgejo, Native: "acme", Host: host},
		{Provider: domain.TrackerProviderForgejo, Native: "group/sub/app", Host: host},
	} {
		if _, err := tr.List(context.Background(), repo, domain.ListFilter{}); err == nil {
			t.Errorf("List(%+v) succeeded", repo)
		}
	}
}

func TestPreflightChecksTheTokenAndCachesSuccess(t *testing.T) {
	tr, fake, _ := newFixture(t)
	if err := tr.Preflight(context.Background()); err == nil {
		t.Fatal("Preflight succeeded without GET /user")
	}
	fake.json("/user", `{"id": 1, "login": "aoadmin"}`)
	if err := tr.Preflight(context.Background()); err != nil {
		t.Fatalf("Preflight: %v", err)
	}
	if err := tr.Preflight(context.Background()); err != nil {
		t.Fatalf("cached Preflight: %v", err)
	}
	calls := 0
	for _, r := range fake.requests {
		if r.URL.Path == "/api/v1/user" {
			calls++
		}
	}
	if calls != 2 {
		t.Errorf("GET /user %d times, want 2 (the failure is retried, the success cached)", calls)
	}
}
