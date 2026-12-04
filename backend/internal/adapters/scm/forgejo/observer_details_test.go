package forgejo

import (
	"context"
	"fmt"
	"net/http"
	"strings"
	"testing"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

// prDetailsFixture is prFixture with a body, labels and requested reviewers.
var prDetailsFixture = strings.NewReplacer(
	`"body": ""`, `"body": "Adds the feature.\n\nCloses #3"`,
	`"labels": []`, `"labels": [{"id": 1, "name": "bug", "color": "#ee0701"}, {"id": 2, "name": " ", "color": "000000"}, {"id": 3, "name": "ui", "color": "1d76db"}]`,
	`"requested_reviewers": []`, `"requested_reviewers": [{"id": 5, "login": "carol", "avatar_url": "BASE/avatars/carol"}], "requested_reviewers_teams": [{"id": 9, "name": "core"}]`,
).Replace(prFixture)

// prCommitsFixture lists the PR's commits newest first, as Forgejo does.
const prCommitsFixture = `[
  {"sha": "c3", "author": null,
   "commit": {"message": "Fix typo", "author": {"name": "Dave", "date": "2026-11-22T10:00:00Z"}, "committer": {"date": "2026-11-22T10:05:00Z"}},
   "created": "2026-11-22T10:05:00Z"},
  {"sha": "c2", "author": {"login": "alice"},
   "commit": {"message": "\nAdd tests\n\nMore words", "author": {"name": "Alice", "date": "2026-11-21T10:00:00Z"}, "committer": {"date": "2026-11-21T10:01:00Z"}},
   "created": "2026-11-21T10:01:00Z"},
  {"sha": "c1", "author": {"login": "alice"},
   "commit": {"message": "Add feature", "author": {"name": "Alice", "date": "2026-11-20T10:00:00Z"}, "committer": {"date": "2026-11-20T10:00:00Z"}},
   "created": "2026-11-20T10:00:00Z"}
]`

const prCommentsFixture = `[
  {"id": 31, "html_url": "/new/app/pulls/7#issuecomment-31", "user": {"login": "bob"}, "original_author": "",
   "body": "Looks good", "created_at": "2026-11-21T09:00:00Z"},
  {"id": 32, "html_url": "BASE/new/app/pulls/7#issuecomment-32", "user": {"login": "renovate[bot]"},
   "body": "Dependency note", "created_at": "2026-11-21T09:30:00Z"},
  {"id": 33, "html_url": "BASE/new/app/pulls/7#issuecomment-33", "user": {"login": ""}, "original_author": "erin",
   "body": "Migrated comment", "created_at": "2026-11-21T10:00:00Z"}
]`

func servePR7Details(fake *fakeForgejo) {
	fake.json("/repos/old/app/pulls/7", prDetailsFixture)
	fake.json("/repos/old/app/commits/headsha/status", statusFixture)
	fake.json("/repos/old/app/pulls/7/reviews", approvedReviewsFixture)
	fake.handle("/repos/old/app/pulls/7/commits", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("X-Total-Count", "120")
		writeFixture(w, r, prCommitsFixture)
	})
	fake.json("/repos/old/app/issues/7/comments", prCommentsFixture)
}

func TestFetchPullRequestsReadsDetails(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	servePR7Details(fake)
	var commitsQuery string
	fake.handle("/repos/old/app/pulls/7/commits", func(w http.ResponseWriter, r *http.Request) {
		commitsQuery = r.URL.RawQuery
		w.Header().Set("X-Total-Count", "120")
		writeFixture(w, r, prCommitsFixture)
	})
	obs, err := p.FetchPullRequests(context.Background(), []ports.SCMPRRef{ref(repo, 7)})
	if err != nil || len(obs) != 1 || !obs[0].Fetched {
		t.Fatalf("FetchPullRequests = %+v, %v", obs, err)
	}
	pr := obs[0].PR
	if pr.DetailsPending {
		t.Fatal("details read succeeded but are marked pending")
	}
	d := pr.Details
	if d == nil {
		t.Fatal("observation carries no details")
	}
	base := "http://" + repo.Host
	if d.Description != "Adds the feature.\n\nCloses #3" || d.DescriptionTruncated {
		t.Fatalf("description = %q (truncated %v)", d.Description, d.DescriptionTruncated)
	}
	if fmt.Sprint(d.Labels) != "[{bug ee0701} {ui 1d76db}]" {
		t.Fatalf("labels = %v", d.Labels)
	}
	if len(d.RequestedReviewers) != 2 ||
		d.RequestedReviewers[0] != (domain.PullRequestRequestedReviewer{Login: "carol", AvatarURL: base + "/avatars/carol"}) ||
		d.RequestedReviewers[1] != (domain.PullRequestRequestedReviewer{Login: "core", IsTeam: true}) {
		t.Fatalf("requested reviewers = %+v", d.RequestedReviewers)
	}
	// Oldest first, with the branch total from X-Total-Count.
	if d.CommitCount != 120 || len(d.Commits) != 3 {
		t.Fatalf("commits = %+v (count %d)", d.Commits, d.CommitCount)
	}
	first, second, last := d.Commits[0], d.Commits[1], d.Commits[2]
	if first.SHA != "c1" || first.Headline != "Add feature" || first.Author != "alice" || !first.CommittedAt.Equal(time.Date(2026, 11, 20, 10, 0, 0, 0, time.UTC)) {
		t.Fatalf("first commit = %+v", first)
	}
	if second.SHA != "c2" || second.Headline != "Add tests" {
		t.Fatalf("second commit = %+v", second)
	}
	if last.SHA != "c3" || last.Author != "Dave" || !last.CommittedAt.Equal(time.Date(2026, 11, 22, 10, 5, 0, 0, time.UTC)) {
		t.Fatalf("last commit = %+v, want the git author name for an unlinked commit", last)
	}
	for _, want := range []string{"verification=false", "files=false", "limit=50"} {
		if !strings.Contains(commitsQuery, want) {
			t.Fatalf("commits query %q lacks %s", commitsQuery, want)
		}
	}
	if len(d.Conversation) != 3 {
		t.Fatalf("conversation = %+v", d.Conversation)
	}
	c0, c1, c2 := d.Conversation[0], d.Conversation[1], d.Conversation[2]
	if c0.ID != "31" || c0.Author != "bob" || c0.IsBot || c0.Body != "Looks good" || c0.URL != base+"/new/app/pulls/7#issuecomment-31" ||
		!c0.CreatedAt.Equal(time.Date(2026, 11, 21, 9, 0, 0, 0, time.UTC)) {
		t.Fatalf("first comment = %+v", c0)
	}
	if c1.Author != "renovate[bot]" || !c1.IsBot {
		t.Fatalf("bot comment = %+v", c1)
	}
	if c2.Author != "erin" {
		t.Fatalf("migrated comment = %+v, want its original author", c2)
	}
}

func TestFetchPullRequestsSkipsUnchangedDetails(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	servePR7Details(fake)
	r := ref(repo, 7)
	r.DetailsUpdatedAt = time.Date(2026, 11, 22, 11, 0, 0, 0, time.UTC) // prFixture's updated_at
	obs, err := p.FetchPullRequests(context.Background(), []ports.SCMPRRef{r})
	if err != nil || !obs[0].Fetched {
		t.Fatalf("FetchPullRequests = %+v, %v", obs, err)
	}
	if obs[0].PR.Details != nil || obs[0].PR.DetailsPending {
		t.Fatalf("details = %+v, pending %v; want none read for an unchanged PR", obs[0].PR.Details, obs[0].PR.DetailsPending)
	}
	if fake.count("/repos/old/app/pulls/7/commits") != 0 || fake.count("/repos/old/app/issues/7/comments") != 0 {
		t.Fatal("an unchanged PR's commits and comments were listed")
	}

	r.DetailsUpdatedAt = r.DetailsUpdatedAt.Add(-time.Minute)
	obs, err = p.FetchPullRequests(context.Background(), []ports.SCMPRRef{r})
	if err != nil || obs[0].PR.Details == nil {
		t.Fatalf("details = %+v, err %v; want them read once updated_at moved", obs[0].PR.Details, err)
	}
}

func TestFetchPullRequestsKeepsStateWhenDetailsFail(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	servePR7Details(fake)
	fake.handle("/repos/old/app/issues/7/comments", func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusInternalServerError)
		_, _ = w.Write([]byte(`{"message":"boom"}`))
	})
	obs, err := p.FetchPullRequests(context.Background(), []ports.SCMPRRef{ref(repo, 7)})
	if err != nil || !obs[0].Fetched {
		t.Fatalf("FetchPullRequests = %+v, %v; a details failure must not fail the observation", obs, err)
	}
	o := obs[0]
	if o.PR.Details != nil || !o.PR.DetailsPending {
		t.Fatalf("details = %+v, pending %v; want none and owed", o.PR.Details, o.PR.DetailsPending)
	}
	if o.CI.Summary != string(domain.CIFailing) || o.Review.Decision != string(domain.ReviewApproved) {
		t.Fatalf("CI = %+v, review = %+v; want the PR's state kept", o.CI, o.Review)
	}
}

func TestFetchPullRequestsDetailsWithNoCommitTotalOrComments(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	servePR7Details(fake)
	fake.json("/repos/old/app/pulls/7/commits", prCommitsFixture) // no X-Total-Count
	fake.json("/repos/old/app/issues/7/comments", `[]`)
	obs, err := p.FetchPullRequests(context.Background(), []ports.SCMPRRef{ref(repo, 7)})
	if err != nil || obs[0].PR.Details == nil {
		t.Fatalf("FetchPullRequests = %+v, %v", obs, err)
	}
	d := obs[0].PR.Details
	if d.CommitCount != 3 {
		t.Fatalf("commit count = %d, want the listed commits without X-Total-Count", d.CommitCount)
	}
	if d.Conversation == nil || len(d.Conversation) != 0 {
		t.Fatalf("conversation = %#v, want an empty, non-nil list", d.Conversation)
	}
}

func TestFetchConversationKeepsTheNewestComments(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	total := domain.MaxPullRequestConversationComments + 5
	parts := make([]string, total)
	for i := range parts {
		parts[i] = fmt.Sprintf(`{"id": %d, "user": {"login": "bob"}, "body": "c%d", "created_at": "2026-11-21T09:00:00Z"}`, i+1, i+1)
	}
	fake.json("/repos/old/app/issues/7/comments", "["+strings.Join(parts, ",")+"]")
	c, err := p.clientFor(repo.Host)
	if err != nil {
		t.Fatal(err)
	}
	got, err := fetchConversation(context.Background(), c, repo, 7)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != domain.MaxPullRequestConversationComments || got[0].ID != "6" || got[len(got)-1].ID != fmt.Sprint(total) {
		t.Fatalf("kept %d comments, %s..%s; want the newest %d", len(got), got[0].ID, got[len(got)-1].ID, domain.MaxPullRequestConversationComments)
	}
}

func TestDetailsFromPRTruncatesAndCaps(t *testing.T) {
	pr := &apiPullRequest{Body: strings.Repeat("a", domain.MaxPullRequestDescriptionBytes-1) + "é"}
	for i := range detailsLabelLimit + 3 {
		pr.Labels = append(pr.Labels, apiLabel{Name: fmt.Sprint("l", i)})
	}
	for i := range detailsReviewerLimit {
		pr.RequestedReviewers = append(pr.RequestedReviewers, apiUser{Login: fmt.Sprint("u", i)})
	}
	pr.RequestedTeams = []apiTeam{{Name: "core"}}
	d := detailsFromPR(pr)
	if !d.DescriptionTruncated || len(d.Description) != domain.MaxPullRequestDescriptionBytes-1 {
		t.Fatalf("description len %d truncated %v; want the split rune dropped", len(d.Description), d.DescriptionTruncated)
	}
	if len(d.Labels) != detailsLabelLimit || len(d.RequestedReviewers) != detailsReviewerLimit {
		t.Fatalf("labels %d, reviewers %d; want each capped", len(d.Labels), len(d.RequestedReviewers))
	}
	if d.Commits == nil || d.Conversation == nil {
		t.Fatal("details lists must be non-nil")
	}
}

func TestCommitHeadline(t *testing.T) {
	for in, want := range map[string]string{
		"Subject":              "Subject",
		"Subject\n\nBody":      "Subject",
		"\r\n  Subject  \r\nx": "Subject",
		"":                     "",
	} {
		if got := commitHeadline(in); got != want {
			t.Errorf("commitHeadline(%q) = %q, want %q", in, got, want)
		}
	}
}
