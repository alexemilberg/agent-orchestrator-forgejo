package forgejo

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	scmobserve "github.com/aoagents/agent-orchestrator/backend/internal/observe/scm"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

// The provider satisfies the observer contract and the optional
// capabilities the multi dispatcher looks for.
var (
	_ scmobserve.Provider = (*Provider)(nil)
	_ interface {
		SCMCredentialsAvailable(context.Context) (bool, error)
		AuthenticatedIdentityForHost(context.Context, string) (ports.SCMIdentity, error)
		ListOpenPRsByBranch(context.Context, ports.SCMRepo, string) ([]ports.SCMPRObservation, error)
	} = (*Provider)(nil)
)

// fakeForgejo routes API paths to handlers and counts hits per path.
type fakeForgejo struct {
	mu     sync.Mutex
	hits   map[string]int
	routes map[string]http.HandlerFunc
}

func newFakeForgejo() *fakeForgejo {
	return &fakeForgejo{hits: map[string]int{}, routes: map[string]http.HandlerFunc{}}
}

func (f *fakeForgejo) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	f.mu.Lock()
	f.hits[r.URL.Path]++
	h := f.routes[r.URL.Path]
	f.mu.Unlock()
	if h == nil {
		http.NotFound(w, r)
		return
	}
	h(w, r)
}

func (f *fakeForgejo) json(path, body string) {
	f.handle(path, func(w http.ResponseWriter, r *http.Request) { writeFixture(w, r, body) })
}

func (f *fakeForgejo) handle(path string, h http.HandlerFunc) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.routes["/api/v1"+path] = h
}

func (f *fakeForgejo) count(path string) int {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.hits["/api/v1"+path]
}

// writeFixture writes body with BASE replaced by the server's own URL, as a
// real instance's ROOT_URL would appear in html_url fields.
func writeFixture(w http.ResponseWriter, r *http.Request, body string) {
	w.Header().Set("Content-Type", "application/json")
	_, _ = w.Write([]byte(strings.ReplaceAll(body, "BASE", "http://"+r.Host)))
}

type fakeClock struct {
	mu sync.Mutex
	t  time.Time
}

func (c *fakeClock) now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.t
}

func (c *fakeClock) advance(d time.Duration) {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.t = c.t.Add(d)
}

func newObserverFixture(t *testing.T) (*Provider, *fakeForgejo, *fakeClock, ports.SCMRepo) {
	t.Helper()
	fake := newFakeForgejo()
	clock := &fakeClock{t: time.Date(2026, 11, 22, 12, 0, 0, 0, time.UTC)}
	p, authority := loopbackProvider(t, fake, ProviderOptions{Token: StaticTokenSource("secret"), Clock: clock.now})
	repo := ports.SCMRepo{Provider: domain.ForgejoProvider, Host: authority, Owner: "old", Name: "app", Repo: "old/app"}
	return p, fake, clock, repo
}

func ref(repo ports.SCMRepo, n int) ports.SCMPRRef {
	return ports.SCMPRRef{Repo: repo, Number: n, URL: fmt.Sprintf("http://%s/%s/pulls/%d", repo.Host, repo.Repo, n)}
}

// prFixture is a PR detail in Forgejo's wire shape. The repository was
// renamed from old/app to new/app, so html_url carries the new name.
const prFixture = `{
  "id": 4242, "url": "BASE/new/app/pulls/7", "number": 7,
  "user": {"id": 1, "login": "alice", "avatar_url": "BASE/avatars/alice"},
  "title": "Add feature", "body": "", "labels": [], "milestone": null,
  "requested_reviewers": [], "state": "open", "draft": false, "is_locked": false,
  "comments": 0, "additions": 10, "deletions": 2, "changed_files": 1,
  "html_url": "BASE/new/app/pulls/7", "diff_url": "BASE/new/app/pulls/7.diff",
  "mergeable": true, "merged": false, "merged_at": null, "merge_commit_sha": null,
  "base": {"label": "main", "ref": "main", "sha": "basesha", "repo_id": 3,
           "repo": {"id": 3, "full_name": "new/app", "default_branch": "main"}},
  "head": {"label": "feat", "ref": "feat", "sha": "headsha", "repo_id": 3,
           "repo": {"id": 3, "full_name": "new/app", "default_branch": "main"}},
  "merge_base": "mergebase",
  "created_at": "2026-11-20T10:00:00+01:00", "updated_at": "2026-11-22T12:00:00+01:00",
  "closed_at": null
}`

// statusFixture is a combined commit status as Forgejo Actions posts it,
// with the embedded repository object the guard must ignore.
const statusFixture = `{
  "state": "failure", "sha": "headsha", "total_count": 2,
  "statuses": [
    {"id": 11, "status": "success", "target_url": "/new/app/actions/runs/1/jobs/0",
     "description": "Successful in 12s", "url": "", "context": "ci / lint (pull_request)",
     "creator": {"login": "alice"}, "created_at": "2026-11-22T11:58:00Z", "updated_at": "2026-11-22T11:58:12Z"},
    {"id": 12, "status": "failure", "target_url": "/new/app/actions/runs/1/jobs/1",
     "description": "Failing after 30s", "url": "", "context": "ci / test (pull_request)",
     "creator": {"login": "alice"}, "created_at": "2026-11-22T11:58:00Z", "updated_at": "2026-11-22T11:58:30Z"}
  ],
  "commit_url": "BASE/api/v1/repos/new/app/git/commits/headsha",
  "repository": {"id": 3, "full_name": "new/app", "updated_at": "2026-11-22T11:59:00Z"},
  "url": "BASE/api/v1/repos/new/app/commits/headsha/status"
}`

const approvedReviewsFixture = `[
  {"id": 1, "user": {"login": "bob"}, "state": "APPROVED", "body": "LGTM", "commit_id": "headsha",
   "stale": false, "official": true, "dismissed": false, "comments_count": 0,
   "submitted_at": "2026-11-22T11:59:00Z", "html_url": "BASE/new/app/pulls/7#issuecomment-1"}
]`

func servePR7(fake *fakeForgejo) {
	fake.json("/repos/old/app/pulls/7", prFixture)
	fake.json("/repos/old/app/commits/headsha/status", statusFixture)
	fake.json("/repos/old/app/pulls/7/reviews", approvedReviewsFixture)
}

func TestFetchPullRequestsBuildsObservation(t *testing.T) {
	p, fake, clock, repo := newObserverFixture(t)
	servePR7(fake)
	obs, err := p.FetchPullRequests(context.Background(), []ports.SCMPRRef{ref(repo, 7)})
	if err != nil || len(obs) != 1 {
		t.Fatalf("FetchPullRequests = %d, %v", len(obs), err)
	}
	o := obs[0]
	base := "http://" + repo.Host
	if !o.Fetched || o.Provider != domain.ForgejoProvider || o.Host != repo.Host || o.Repo != "new/app" || !o.ObservedAt.Equal(clock.now()) {
		t.Fatalf("observation header = %+v", o)
	}
	pr := o.PR
	if pr.ProviderID != "4242" || pr.URL != base+"/new/app/pulls/7" || pr.URLAlias != base+"/old/app/pulls/7" ||
		pr.State != string(domain.PRStateOpen) || pr.SourceBranch != "feat" || pr.TargetBranch != "main" ||
		pr.HeadSHA != "headsha" || pr.BaseSHA != "mergebase" || pr.HeadRepo != "new/app" || pr.BaseRepo != "new/app" ||
		pr.HeadFromFork || pr.Author != "alice" || pr.Additions != 10 || pr.ChangedFiles != 1 || pr.ProviderMergeable != "true" {
		t.Fatalf("PR = %+v", pr)
	}
	if o.CI.Summary != string(domain.CIFailing) || len(o.CI.Checks) != 2 || len(o.CI.FailedChecks) != 1 || o.CI.FailedFingerprint == "" {
		t.Fatalf("CI = %+v", o.CI)
	}
	failed := o.CI.FailedChecks[0]
	if failed.Name != "ci / test (pull_request)" || failed.Status != string(domain.PRCheckFailed) || failed.ProviderID != "12" || failed.URL != base+"/new/app/actions/runs/1/jobs/1" ||
		!strings.Contains(failed.LogTail, "Failing after 30s") || !strings.Contains(failed.LogTail, base+"/new/app/actions/runs/1/jobs/1") {
		t.Fatalf("failed check = %+v", failed)
	}
	if o.Review.Decision != string(domain.ReviewApproved) {
		t.Fatalf("review decision = %q", o.Review.Decision)
	}
	if o.Mergeability.State != string(domain.MergeBlocked) || strings.Join(o.Mergeability.Blockers, ",") != "ci_failing" {
		t.Fatalf("mergeability = %+v", o.Mergeability)
	}
}

func TestFetchPullRequestsKeepsPositionsAndPlaceholders(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	for _, n := range []int{1, 3} {
		body := strings.ReplaceAll(prFixture, `"number": 7`, fmt.Sprintf(`"number": %d`, n))
		fake.json(fmt.Sprintf("/repos/old/app/pulls/%d", n), body)
		fake.json(fmt.Sprintf("/repos/old/app/pulls/%d/reviews", n), `[]`)
	}
	fake.json("/repos/old/app/commits/headsha/status", statusFixture)
	fake.handle("/repos/old/app/pulls/2", func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusInternalServerError)
		_, _ = w.Write([]byte(`{"message":"database is locked"}`))
	})
	refs := []ports.SCMPRRef{ref(repo, 1), ref(repo, 2), ref(repo, 3)}
	obs, err := p.FetchPullRequests(context.Background(), refs)
	if err == nil || !strings.Contains(err.Error(), "database is locked") {
		t.Fatalf("err = %v, want the failed PR's error", err)
	}
	if len(obs) != 3 || !obs[0].Fetched || obs[0].PR.Number != 1 || !obs[2].Fetched || obs[2].PR.Number != 3 {
		t.Fatalf("observations not aligned with refs: %+v", obs)
	}
	ph := obs[1]
	if ph.Fetched || ph.Error == nil || ph.Provider != domain.ForgejoProvider || ph.PR.Number != 2 || ph.PR.URL != refs[1].URL || ph.Repo != "old/app" {
		t.Fatalf("placeholder = %+v", ph)
	}
}

func TestFetchPullRequestsFailsWholeObservationOnSubFetchError(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	fake.json("/repos/old/app/pulls/7", prFixture)
	fake.json("/repos/old/app/commits/headsha/status", statusFixture)
	fake.handle("/repos/old/app/pulls/7/reviews", func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Retry-After", "30")
		w.WriteHeader(http.StatusTooManyRequests)
	})
	obs, err := p.FetchPullRequests(context.Background(), []ports.SCMPRRef{ref(repo, 7)})
	if !errors.Is(err, ErrRateLimited) || obs[0].Fetched || !errors.Is(obs[0].Error, ErrRateLimited) {
		t.Fatalf("obs = %+v, err = %v; want a rate-limited placeholder", obs[0], err)
	}
}

func TestFetchPullRequestsRejectsOversizedBatchAndUnlistedHosts(t *testing.T) {
	p, _, _, repo := newObserverFixture(t)
	if _, err := p.FetchPullRequests(context.Background(), make([]ports.SCMPRRef, maxBatchSize+1)); err == nil {
		t.Fatal("oversized batch must fail")
	}
	evil := repo
	evil.Host = "evil.example"
	obs, err := p.FetchPullRequests(context.Background(), []ports.SCMPRRef{ref(evil, 1)})
	if !errors.Is(err, ErrHostNotAllowed) || obs[0].Fetched {
		t.Fatalf("obs = %+v, err = %v", obs[0], err)
	}
}

func TestListPRsByRepoStopsAtTheCursor(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	pr := func(n int, updated string) string {
		return fmt.Sprintf(`{"id": %d, "number": %d, "state": "open", "html_url": "BASE/old/app/pulls/%d", "updated_at": %q,
		  "head": {"ref": "b%d", "sha": "s%d", "repo_id": 3}, "base": {"ref": "main", "repo_id": 3}}`, 100+n, n, n, updated, n, n)
	}
	var pages []string
	fake.handle("/repos/old/app/pulls", func(w http.ResponseWriter, r *http.Request) {
		q := r.URL.Query()
		pages = append(pages, q.Get("page"))
		if q.Get("state") != "all" || q.Get("sort") != "recentupdate" || q.Get("limit") != pageLimit {
			t.Errorf("query = %v", q)
		}
		if q.Get("page") == "2" {
			writeFixture(w, r, "["+pr(3, "2026-11-22T10:00:00Z")+","+pr(4, "2026-11-22T09:00:00Z")+"]")
			return
		}
		w.Header().Set("Link", `</api/v1/repos/old/app/pulls?limit=50&page=2&sort=recentupdate&state=all>; rel="next"`)
		writeFixture(w, r, "["+pr(1, "2026-11-22T12:00:00Z")+","+pr(2, "2026-11-22T11:00:00Z")+"]")
	})
	ctx := context.Background()
	got, err := p.ListPRsByRepo(ctx, repo, time.Date(2026, 11, 22, 10, 30, 0, 0, time.UTC))
	if err != nil || len(got) != 2 || got[0].Number != 1 || got[1].Number != 2 {
		t.Fatalf("incremental listing = %+v, %v", got, err)
	}
	all, err := p.ListPRsByRepo(ctx, repo, time.Time{})
	if err != nil || len(all) != 4 {
		t.Fatalf("full listing = %d PRs, %v", len(all), err)
	}
	if all[0].ProviderID != "101" || all[0].HeadRepo != "old/app" || all[0].SourceBranch != "b1" {
		t.Fatalf("listed PR = %+v", all[0])
	}
	// Listed PRs are reused by FetchPullRequests in the same cycle.
	fake.json("/repos/old/app/commits/s1/status", `{"state": "", "total_count": 0, "statuses": []}`)
	fake.json("/repos/old/app/pulls/1/reviews", `[]`)
	if _, err := p.FetchPullRequests(ctx, []ports.SCMPRRef{ref(repo, 1)}); err != nil {
		t.Fatal(err)
	}
	if n := fake.count("/repos/old/app/pulls/1"); n != 0 {
		t.Fatalf("detail fetched %d times despite a fresh listing", n)
	}
}

func TestFetchPullRequestsRefetchesAfterListingCacheExpires(t *testing.T) {
	p, fake, clock, repo := newObserverFixture(t)
	servePR7(fake)
	fake.handle("/repos/old/app/pulls", func(w http.ResponseWriter, r *http.Request) { writeFixture(w, r, "["+prFixture+"]") })
	ctx := context.Background()
	if _, err := p.ListPRsByRepo(ctx, repo, time.Time{}); err != nil {
		t.Fatal(err)
	}
	clock.advance(cacheTTL + time.Second)
	if _, err := p.FetchPullRequests(ctx, []ports.SCMPRRef{ref(repo, 7)}); err != nil {
		t.Fatal(err)
	}
	if n := fake.count("/repos/old/app/pulls/7"); n != 1 {
		t.Fatalf("detail fetched %d times after the cache expired, want 1", n)
	}
}

func TestListOpenPRsByBranchSkipsOtherBranchesAndForks(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	fake.handle("/repos/old/app/pulls", func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Query().Get("state") != "open" {
			t.Errorf("state = %q, want open", r.URL.Query().Get("state"))
		}
		writeFixture(w, r, `[
		  {"id": 1, "number": 1, "state": "open", "html_url": "BASE/old/app/pulls/1", "head": {"ref": "feat", "repo_id": 3}, "base": {"ref": "main", "repo_id": 3}},
		  {"id": 2, "number": 2, "state": "open", "html_url": "BASE/old/app/pulls/2", "head": {"ref": "feat", "repo_id": 9, "repo": {"id": 9, "full_name": "mallory/app"}}, "base": {"ref": "main", "repo_id": 3}},
		  {"id": 3, "number": 3, "state": "open", "html_url": "BASE/old/app/pulls/3", "head": {"ref": "other", "repo_id": 3}, "base": {"ref": "main", "repo_id": 3}}
		]`)
	})
	got, err := p.ListOpenPRsByBranch(context.Background(), repo, "feat")
	if err != nil || len(got) != 1 || got[0].Number != 1 || got[0].BaseRepo != "old/app" {
		t.Fatalf("ListOpenPRsByBranch = %+v, %v", got, err)
	}
}

func TestPRObservationStatesAndForks(t *testing.T) {
	repo := ports.SCMRepo{Provider: domain.ForgejoProvider, Host: "codeberg.org", Owner: "o", Name: "r", Repo: "o/r"}
	sha := "m"
	for _, tc := range []struct {
		name  string
		pr    apiPullRequest
		check func(ports.SCMPRObservation) bool
	}{
		{"draft flag", apiPullRequest{State: "open", Draft: true}, func(o ports.SCMPRObservation) bool { return o.State == "draft" && o.Draft }},
		{"WIP title", apiPullRequest{State: "open", Title: "[WIP] thing"}, func(o ports.SCMPRObservation) bool { return o.State == "draft" }},
		{"merged", apiPullRequest{State: "closed", Merged: true, MergeCommitSHA: &sha}, func(o ports.SCMPRObservation) bool {
			return o.State == "merged" && o.Merged && !o.Closed && o.MergeCommitSHA == "m"
		}},
		{"closed", apiPullRequest{State: "closed", Title: "WIP: abandoned"}, func(o ports.SCMPRObservation) bool { return o.State == "closed" && o.Closed }},
		{"fork", apiPullRequest{State: "open", Head: apiBranch{Ref: "x", RepoID: 9, Repo: &apiRepo{FullName: "mallory/r"}}, Base: apiBranch{RepoID: 3}},
			func(o ports.SCMPRObservation) bool { return o.HeadFromFork && o.HeadRepo == "mallory/r" }},
		{"deleted fork", apiPullRequest{State: "open", Head: apiBranch{RepoID: 9}, Base: apiBranch{RepoID: 3}},
			func(o ports.SCMPRObservation) bool { return o.HeadFromFork && o.HeadRepo == "" }},
		{"default branch head", apiPullRequest{State: "open", HTMLURL: "https://codeberg.org/o/r/pulls/1", Head: apiBranch{Ref: "main", RepoID: 3}, Base: apiBranch{RepoID: 3, Repo: &apiRepo{FullName: "o/r", DefaultBranch: "main"}}},
			func(o ports.SCMPRObservation) bool { return o.HeadIsDefaultBranch && o.HeadRepo == "o/r" }},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if o := prObservation(repo, &tc.pr); !tc.check(o) {
				t.Fatalf("prObservation = %+v", o)
			}
		})
	}
}

func TestRepoPRListGuard(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	body := `[{"id": 1, "number": 1, "updated_at": "2026-11-22T12:00:00Z"}]`
	fake.handle("/repos/old/app/pulls", func(w http.ResponseWriter, r *http.Request) {
		q := r.URL.Query()
		if q.Get("state") != "all" || q.Get("limit") != "1" || q.Get("sort") != "recentupdate" {
			t.Errorf("guard query = %v", q)
		}
		writeFixture(w, r, body)
	})
	ctx := context.Background()
	first, err := p.RepoPRListGuard(ctx, repo, "")
	if err != nil || first.ETag == "" || first.NotModified {
		t.Fatalf("first guard = %+v, %v", first, err)
	}
	same, _ := p.RepoPRListGuard(ctx, repo, first.ETag)
	if !same.NotModified || same.ETag != first.ETag {
		t.Fatalf("unchanged guard = %+v", same)
	}
	body = `[{"id": 2, "number": 2, "updated_at": "2026-11-22T12:05:00Z"}]`
	changed, _ := p.RepoPRListGuard(ctx, repo, first.ETag)
	if changed.NotModified {
		t.Fatal("a new most-recent PR must change the guard")
	}
}

func TestCommitChecksGuardIgnoresTheEmbeddedRepository(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	body := statusFixture
	fake.handle("/repos/old/app/commits/headsha/status", func(w http.ResponseWriter, r *http.Request) { writeFixture(w, r, body) })
	ctx := context.Background()
	first, err := p.CommitChecksGuard(ctx, repo, "headsha", "")
	if err != nil || first.NotModified {
		t.Fatalf("first = %+v, %v", first, err)
	}
	body = strings.Replace(statusFixture, `"updated_at": "2026-11-22T11:59:00Z"`, `"updated_at": "2026-11-22T12:30:00Z"`, 1)
	if g, _ := p.CommitChecksGuard(ctx, repo, "headsha", first.ETag); !g.NotModified {
		t.Fatal("a push elsewhere in the repository must not change the guard")
	}
	body = strings.Replace(statusFixture, `"status": "failure"`, `"status": "pending"`, 1)
	if g, _ := p.CommitChecksGuard(ctx, repo, "headsha", first.ETag); g.NotModified {
		t.Fatal("a status change must change the guard")
	}
	if _, err := p.CommitChecksGuard(ctx, repo, "", ""); !errors.Is(err, ErrNotFound) {
		t.Fatalf("empty SHA err = %v", err)
	}
}

func TestFetchCIStatesAndPagination(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	c, err := p.clientFor(repo.Host)
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	fake.json("/repos/old/app/commits/none/status", `{"state": "", "total_count": 0, "statuses": []}`)
	if ci, err := p.fetchCI(ctx, c, repo, "none"); err != nil || ci.Summary != string(domain.CIUnknown) {
		t.Fatalf("no statuses = %+v, %v", ci, err)
	}
	if ci, err := p.fetchCI(ctx, c, repo, ""); err != nil || ci.Summary != string(domain.CIUnknown) {
		t.Fatalf("no SHA = %+v, %v", ci, err)
	}
	// Two pages; older servers name the item field "state".
	fake.handle("/repos/old/app/commits/paged/status", func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Query().Get("page") == "2" {
			writeFixture(w, r, `{"state": "pending", "total_count": 2, "statuses": [{"id": 2, "state": "pending", "context": "b"}]}`)
			return
		}
		w.Header().Set("Link", `</api/v1/repos/old/app/commits/paged/status?limit=50&page=2>; rel="next"`)
		writeFixture(w, r, `{"state": "pending", "total_count": 2, "statuses": [{"id": 1, "state": "success", "context": "a"}]}`)
	})
	ci, err := p.fetchCI(ctx, c, repo, "paged")
	if err != nil || ci.Summary != string(domain.CIPending) || len(ci.Checks) != 2 || ci.Checks[0].Status != string(domain.PRCheckPassed) ||
		ci.Checks[1].Status != string(domain.PRCheckQueued) || len(ci.FailedChecks) != 0 || ci.FailedFingerprint != "" {
		t.Fatalf("paged CI = %+v, %v", ci, err)
	}
	for state, want := range map[string]domain.CIState{
		"success": domain.CIPassing, "warning": domain.CIPassing, "skipped": domain.CIPassing,
		"failure": domain.CIFailing, "error": domain.CIFailing, "pending": domain.CIPending, "": domain.CIUnknown, "odd": domain.CIUnknown,
	} {
		if got := combinedStateToCI(state); got != want {
			t.Errorf("combinedStateToCI(%q) = %q, want %q", state, got, want)
		}
	}
	for status, want := range map[string]domain.PRCheckStatus{
		"success": domain.PRCheckPassed, "warning": domain.PRCheckPassed, "failure": domain.PRCheckFailed, "error": domain.PRCheckFailed,
		"pending": domain.PRCheckQueued, "skipped": domain.PRCheckSkipped, "odd": domain.PRCheckUnknown,
	} {
		if got := statusToCheck(status); got != want {
			t.Errorf("statusToCheck(%q) = %q, want %q", status, got, want)
		}
	}
}

func TestFetchFailedCheckLogTailIsUnsupported(t *testing.T) {
	p, _, _, repo := newObserverFixture(t)
	if _, err := p.FetchFailedCheckLogTail(context.Background(), repo, ports.SCMCheckObservation{ProviderID: "1"}); !errors.Is(err, ports.ErrSCMUnsupported) {
		t.Fatalf("err = %v, want ErrSCMUnsupported", err)
	}
}

func review(id int64, who, state string) apiReview {
	return apiReview{ID: id, User: &apiUser{Login: who}, State: state}
}

func TestReviewDecision(t *testing.T) {
	requested := []apiUser{{Login: "carol"}}
	dismissed := review(1, "bob", "APPROVED")
	dismissed.Dismissed = true
	for _, tc := range []struct {
		name      string
		reviews   []apiReview
		requested []apiUser
		want      domain.ReviewDecision
	}{
		{"nothing", nil, nil, domain.ReviewNone},
		{"requested", nil, requested, domain.ReviewRequired},
		{"approved", []apiReview{review(1, "bob", "APPROVED")}, requested, domain.ReviewApproved},
		{"changes beat approvals", []apiReview{review(1, "bob", "APPROVED"), review(2, "dave", "REQUEST_CHANGES")}, nil, domain.ReviewChangesRequest},
		{"later approval replaces changes", []apiReview{review(1, "bob", "REQUEST_CHANGES"), review(2, "bob", "APPROVED")}, nil, domain.ReviewApproved},
		{"comment keeps approval", []apiReview{review(1, "bob", "APPROVED"), review(2, "bob", "COMMENT")}, nil, domain.ReviewApproved},
		{"dismissed", []apiReview{dismissed}, nil, domain.ReviewNone},
		{"re-requested", []apiReview{review(1, "bob", "APPROVED"), review(2, "bob", "REQUEST_REVIEW")}, []apiUser{{Login: "bob"}}, domain.ReviewRequired},
		{"pending draft ignored", []apiReview{review(1, "bob", "PENDING")}, nil, domain.ReviewNone},
		{"order by id", []apiReview{review(2, "bob", "APPROVED"), review(1, "bob", "REQUEST_CHANGES")}, nil, domain.ReviewApproved},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := reviewDecision(tc.reviews, tc.requested); got != tc.want {
				t.Fatalf("reviewDecision = %q, want %q", got, tc.want)
			}
		})
	}
}

func TestMergeabilityWaitsBeforeReportingAConflict(t *testing.T) {
	p, _, clock, repo := newObserverFixture(t)
	pr := &apiPullRequest{ID: 1, Number: 1, State: "open", Mergeable: false, Head: apiBranch{SHA: "a"}}
	check := func(label, want string) {
		t.Helper()
		if got := p.mergeability(repo, pr, string(domain.CIPassing), domain.ReviewNone, clock.now()); got.State != want {
			t.Fatalf("%s: mergeability = %+v, want %s", label, got, want)
		}
	}
	check("first sight", string(domain.MergeUnknown))
	clock.advance(conflictDelay - time.Second)
	check("just before the delay", string(domain.MergeUnknown))
	clock.advance(time.Second)
	check("after the delay", string(domain.MergeConflicting))
	pr.Head.SHA = "b"
	check("new head restarts the delay", string(domain.MergeUnknown))
	pr.Mergeable = true
	check("mergeable", string(domain.MergeMergeable))
	pr.Mergeable = false
	check("false again after mergeable restarts the delay", string(domain.MergeUnknown))
}

func TestMergeabilityBlockers(t *testing.T) {
	p, _, clock, repo := newObserverFixture(t)
	now := clock.now()
	open := apiPullRequest{ID: 1, Number: 1, State: "open", Mergeable: true, Head: apiBranch{SHA: "a"}}
	draft := open
	draft.Draft, draft.Mergeable = true, false
	closed := open
	closed.State = "closed"
	for _, tc := range []struct {
		name     string
		pr       apiPullRequest
		ci       domain.CIState
		decision domain.ReviewDecision
		state    domain.Mergeability
		blockers string
	}{
		{"clean", open, domain.CIPassing, domain.ReviewApproved, domain.MergeMergeable, ""},
		{"draft is not a conflict", draft, domain.CIPassing, domain.ReviewNone, domain.MergeBlocked, "draft"},
		{"closed", closed, domain.CIPassing, domain.ReviewNone, domain.MergeUnknown, ""},
		{"ci failing and changes requested", open, domain.CIFailing, domain.ReviewChangesRequest, domain.MergeBlocked, "ci_failing,changes_requested"},
		{"review required", open, domain.CIPending, domain.ReviewRequired, domain.MergeBlocked, "review_required"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got := p.mergeability(repo, &tc.pr, string(tc.ci), tc.decision, now)
			if got.State != string(tc.state) || strings.Join(got.Blockers, ",") != tc.blockers || got.Mergeable != (tc.state == domain.MergeMergeable) {
				t.Fatalf("mergeability = %+v", got)
			}
		})
	}
}

func TestFetchReviewThreads(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	fake.json("/repos/old/app/pulls/7", strings.Replace(prFixture, `"requested_reviewers": []`, `"requested_reviewers": [{"login": "carol"}]`, 1))
	fake.json("/repos/old/app/pulls/7/reviews", `[
	  {"id": 1, "user": {"login": "bob"}, "state": "APPROVED", "body": "LGTM", "commit_id": "headsha", "comments_count": 0, "submitted_at": "2026-11-22T10:00:00Z", "html_url": "BASE/new/app/pulls/7#r1"},
	  {"id": 2, "user": {"login": "dave"}, "state": "COMMENT", "body": "", "comments_count": 2},
	  {"id": 3, "user": {"login": "erin"}, "state": "REQUEST_CHANGES", "body": "Please fix", "comments_count": 1},
	  {"id": 4, "user": {"login": "alice"}, "state": "PENDING", "comments_count": 1},
	  {"id": 5, "user": {"login": "carol"}, "state": "REQUEST_REVIEW", "comments_count": 0},
	  {"id": 6, "user": {"login": "frank"}, "state": "APPROVED", "dismissed": true, "comments_count": 1}
	]`)
	fake.json("/repos/old/app/pulls/7/reviews/2/comments", `[
	  {"id": 20, "body": "Why?", "user": {"login": "dave"}, "resolver": null, "pull_request_review_id": 2, "path": "a.go", "position": 10, "original_position": 10, "html_url": "BASE/new/app/pulls/7#issuecomment-20", "created_at": "2026-11-22T10:01:00Z"},
	  {"id": 21, "body": "Lint", "user": {"login": "lint-bot"}, "resolver": null, "pull_request_review_id": 2, "path": "b.go", "position": 3, "original_position": 3}
	]`)
	fake.json("/repos/old/app/pulls/7/reviews/3/comments", `[
	  {"id": 30, "body": "Fixed it", "user": {"login": "erin"}, "resolver": {"login": "alice"}, "pull_request_review_id": 3, "path": "a.go", "position": 10, "original_position": 10}
	]`)
	got, err := p.FetchReviewThreads(context.Background(), ref(repo, 7))
	if err != nil {
		t.Fatal(err)
	}
	if got.Decision != string(domain.ReviewChangesRequest) || got.Partial {
		t.Fatalf("decision = %q partial=%v", got.Decision, got.Partial)
	}
	if len(got.Reviews) != 3 || got.Reviews[0].ID != "review:1" || got.Reviews[0].State != string(domain.ReviewApproved) ||
		got.Reviews[0].Body != "LGTM" || got.Reviews[0].TargetSHA != "headsha" || got.Reviews[2].State != string(domain.ReviewChangesRequest) {
		t.Fatalf("reviews = %+v", got.Reviews)
	}
	if len(got.Threads) != 2 {
		t.Fatalf("threads = %+v", got.Threads)
	}
	a, b := got.Threads[0], got.Threads[1]
	if a.ID != "20" || a.Path != "a.go" || a.Line != 10 || !a.Resolved || a.IsBot || len(a.Comments) != 2 ||
		a.Comments[1].ID != "30" || a.Comments[1].ReviewID != "3" || a.Comments[0].URL == "" {
		t.Fatalf("thread a = %+v", a)
	}
	if b.ID != "21" || b.Resolved || !b.IsBot || !b.Comments[0].IsBot {
		t.Fatalf("thread b = %+v", b)
	}
	for _, id := range []string{"4", "5", "6"} {
		if n := fake.count("/repos/old/app/pulls/7/reviews/" + id + "/comments"); n != 0 {
			t.Errorf("comments of review %s fetched %d times; drafts, requests and dismissed reviews are skipped", id, n)
		}
	}
}

func TestFetchReviewThreadsReusesReviewsFromTheSameCycle(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	servePR7(fake)
	ctx := context.Background()
	if _, err := p.FetchPullRequests(ctx, []ports.SCMPRRef{ref(repo, 7)}); err != nil {
		t.Fatal(err)
	}
	if _, err := p.FetchReviewThreads(ctx, ref(repo, 7)); err != nil {
		t.Fatal(err)
	}
	if n := fake.count("/repos/old/app/pulls/7/reviews"); n != 1 {
		t.Fatalf("reviews fetched %d times, want 1", n)
	}
}

func TestReviewThreadsBoundCommentsPerThread(t *testing.T) {
	var comments []apiReviewComment
	for i := 1; i <= reviewCommentLimitPerThread+2; i++ {
		comments = append(comments, apiReviewComment{ID: int64(i), Path: "a.go", Position: 1, User: &apiUser{Login: "bob"}})
	}
	threads := reviewThreads(comments)
	if len(threads) != 1 || len(threads[0].Comments) != reviewCommentLimitPerThread {
		t.Fatalf("threads = %+v", threads)
	}
}

func TestReviewThreadsMarkOldFileLinesLeft(t *testing.T) {
	threads := reviewThreads([]apiReviewComment{
		{ID: 1, Path: "a.go", Position: 4, User: &apiUser{Login: "bob"}},
		{ID: 2, Path: "a.go", OriginalPosition: 9, User: &apiUser{Login: "bob"}},
	})
	if len(threads) != 2 {
		t.Fatalf("threads = %+v", threads)
	}
	if threads[0].Line != 4 || threads[0].Side != "" {
		t.Fatalf("new-file thread = %+v, want line 4 and no side", threads[0])
	}
	if threads[1].Line != 9 || threads[1].Side != "LEFT" {
		t.Fatalf("old-file thread = %+v, want line 9 on LEFT", threads[1])
	}
}

func TestPRFixtureDecodesLikeTheAPI(t *testing.T) {
	var pr apiPullRequest
	if err := json.Unmarshal([]byte(strings.ReplaceAll(prFixture, "BASE", "https://codeberg.org")), &pr); err != nil {
		t.Fatal(err)
	}
	if pr.ID != 4242 || pr.Head.Repo == nil || pr.MergeCommitSHA != nil || pr.UpdatedAt == nil || pr.UpdatedAt.UTC().Hour() != 11 {
		t.Fatalf("decoded = %+v", pr)
	}
}

func TestFetchReviewThreadsCapsCommentFetches(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	fake.json("/repos/old/app/pulls/7", prFixture)
	var reviews []string
	for i := 1; i <= maxReviewCommentFetches+1; i++ {
		reviews = append(reviews, fmt.Sprintf(`{"id": %d, "user": {"login": "bob"}, "state": "COMMENT", "comments_count": 1}`, i))
		fake.json(fmt.Sprintf("/repos/old/app/pulls/7/reviews/%d/comments", i), `[]`)
	}
	fake.json("/repos/old/app/pulls/7/reviews", "["+strings.Join(reviews, ",")+"]")
	got, err := p.FetchReviewThreads(context.Background(), ref(repo, 7))
	if err != nil || !got.Partial || len(got.Reviews) != maxReviewCommentFetches+1 {
		t.Fatalf("partial=%v reviews=%d err=%v", got.Partial, len(got.Reviews), err)
	}
	if n := fake.count(fmt.Sprintf("/repos/old/app/pulls/7/reviews/%d/comments", maxReviewCommentFetches+1)); n != 0 {
		t.Fatalf("comment fetch past the cap ran %d times", n)
	}
}

func TestClientWebURLResolvesRelativeLinks(t *testing.T) {
	c, err := NewClient(ClientOptions{BaseURL: "http://localhost:3300"})
	if err != nil {
		t.Fatal(err)
	}
	for in, want := range map[string]string{
		"/o/r/actions/runs/1/jobs/0":   "http://localhost:3300/o/r/actions/runs/1/jobs/0",
		"https://ci.example.com/run/1": "https://ci.example.com/run/1",
		"//evil.example/x":             "//evil.example/x",
		"":                             "",
	} {
		if got := c.webURL(in); got != want {
			t.Errorf("webURL(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestCommitChecksGuardChangesOnceTheConflictDelayElapses(t *testing.T) {
	p, fake, clock, repo := newObserverFixture(t)
	fake.json("/repos/old/app/commits/headsha/status", statusFixture)
	fake.json("/repos/old/app/commits/othersha/status", statusFixture)
	ctx := context.Background()
	pr := &apiPullRequest{ID: 4242, Number: 7, State: "open", Mergeable: false, Head: apiBranch{SHA: "headsha"}}
	p.mergeability(repo, pr, string(domain.CIPassing), domain.ReviewNone, clock.now()) // first sight of mergeable=false
	before, err := p.CommitChecksGuard(ctx, repo, "headsha", "")
	if err != nil {
		t.Fatal(err)
	}
	clock.advance(conflictDelay - time.Second)
	if g, _ := p.CommitChecksGuard(ctx, repo, "headsha", before.ETag); !g.NotModified {
		t.Fatal("guard changed before the conflict delay elapsed")
	}
	clock.advance(time.Second)
	due, _ := p.CommitChecksGuard(ctx, repo, "headsha", before.ETag)
	if due.NotModified {
		t.Fatal("guard must change once the conflict delay elapses, so the observer confirms the conflict")
	}
	clock.advance(time.Minute)
	if g, _ := p.CommitChecksGuard(ctx, repo, "headsha", due.ETag); !g.NotModified {
		t.Fatal("guard must stay stable after the one confirmation change")
	}
	// Same statuses, other head: it hashes like headsha did before the delay.
	if g, err := p.CommitChecksGuard(ctx, repo, "othersha", before.ETag); err != nil || !g.NotModified {
		t.Fatalf("another head must not inherit the conflict marker: %+v, %v", g, err)
	}
}
