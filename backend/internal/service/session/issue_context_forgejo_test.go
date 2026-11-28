package session

// forgejo: fork-only tests for Forgejo issue references (--issue) and issue
// context. A Forgejo reference resolves to the Forgejo tracker on the listed
// instance, never to another provider's tracker.

import (
	"context"
	"strings"
	"testing"

	trackermulti "github.com/aoagents/agent-orchestrator/backend/internal/adapters/tracker/multi"
	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

var forgejoOrigin = staticSCM{repo: ports.SCMRepo{
	Provider: domain.ForgejoProvider,
	Host:     "codeberg.org",
	Owner:    "alice",
	Name:     "app",
	Repo:     "alice/app",
}}

func forgejoTestHosts(t *testing.T) {
	t.Helper()
	t.Cleanup(domain.SetForgejoHostsForTest([]string{"codeberg.org", "git.example.com:3000", "http://localhost:3300"}))
}

func TestTrackerIDForIssueForgejo(t *testing.T) {
	forgejoTestHosts(t)
	codeberg := domain.ProjectRecord{RepoOriginURL: "https://codeberg.org/alice/app.git"}
	selfHosted := domain.ProjectRecord{RepoOriginURL: "ssh://git@git.example.com:2222/team/app.git"}
	github := domain.ProjectRecord{RepoOriginURL: "https://github.com/alice/app.git"}
	fj := func(native, host string) domain.TrackerID {
		return domain.TrackerID{Provider: domain.TrackerProviderForgejo, Native: native, Host: host}
	}
	for _, tc := range []struct {
		name    string
		svc     *Service
		issue   string
		project domain.ProjectRecord
		want    domain.TrackerID
	}{
		{"plain number on a Forgejo origin", NewWithDeps(Deps{SCM: forgejoOrigin}), "42", codeberg, fj("alice/app#42", "codeberg.org")},
		{"issue URL", NewWithDeps(Deps{}), "https://codeberg.org/bob/lib/issues/7", github, fj("bob/lib#7", "codeberg.org")},
		{"issue URL on a self-hosted port", NewWithDeps(Deps{}), "https://git.example.com:3000/team/app/issues/3", github, fj("team/app#3", "git.example.com:3000")},
		{"loopback http issue URL", NewWithDeps(Deps{}), "http://localhost:3300/aoadmin/demo/issues/1", github, fj("aoadmin/demo#1", "localhost:3300")},
		{"owner/repo#N on a Forgejo project", NewWithDeps(Deps{}), "bob/lib#9", selfHosted, fj("bob/lib#9", "git.example.com:3000")},
		{"owner/repo#N on a GitHub project stays GitHub", NewWithDeps(Deps{}), "bob/lib#9", github, domain.TrackerID{Provider: domain.TrackerProviderGitHub, Native: "bob/lib#9"}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got, ok := tc.svc.trackerIDForIssue(ports.SpawnConfig{IssueID: domain.IssueID(tc.issue)}, tc.project)
			if !ok || got != tc.want {
				t.Fatalf("trackerIDForIssue(%q) = %+v, %v; want %+v", tc.issue, got, ok, tc.want)
			}
		})
	}
}

func TestForgejoIssueURLRejectsOtherShapes(t *testing.T) {
	forgejoTestHosts(t)
	for _, raw := range []string{
		"https://unlisted.example.com/o/r/issues/1", // not a listed instance
		"http://codeberg.org/o/r/issues/1",          // plain http on an https instance
		"https://codeberg.org/o/r/pulls/1",          // a pull request
		"https://codeberg.org/o/r/issues/0",         // bad number
		"https://codeberg.org/group/sub/r/issues/1", // no nested namespaces
		"https://user:pw@codeberg.org/o/r/issues/1", // credentials
	} {
		if id, ok := forgejoIssueURL(raw); ok {
			t.Errorf("forgejoIssueURL(%q) = %+v, want no match", raw, id)
		}
	}
}

func TestWithIssueContextForgejo(t *testing.T) {
	forgejoTestHosts(t)
	fake := &fakeTracker{issue: domain.Issue{
		ID:    domain.TrackerID{Provider: domain.TrackerProviderForgejo, Native: "alice/app#42", Host: "codeberg.org"},
		Title: "Crash on start",
		Body:  "Steps to reproduce",
		State: domain.IssueOpen,
		URL:   "https://codeberg.org/alice/app/issues/42",
	}}
	svc := NewWithDeps(Deps{SCM: forgejoOrigin, Tracker: trackermulti.New(trackermulti.NamedTracker{Key: string(domain.TrackerProviderForgejo), Tracker: fake})})
	got := svc.withIssueContext(context.Background(), ports.SpawnConfig{IssueID: "42"}, domain.ProjectRecord{RepoOriginURL: "https://codeberg.org/alice/app.git"})
	if len(fake.ids) != 1 || fake.ids[0].Host != "codeberg.org" || fake.ids[0].Native != "alice/app#42" {
		t.Fatalf("tracker asked for %+v", fake.ids)
	}
	if !strings.Contains(got.IssueContext, "Crash on start") {
		t.Errorf("IssueContext = %q, want the issue's title", got.IssueContext)
	}
}

func TestWithIssueContextSkipsForgejoWithoutATracker(t *testing.T) {
	forgejoTestHosts(t)
	svc := NewWithDeps(Deps{SCM: forgejoOrigin, Tracker: trackermulti.New()})
	cfg := ports.SpawnConfig{IssueID: "42"}
	got := svc.withIssueContext(context.Background(), cfg, domain.ProjectRecord{RepoOriginURL: "https://codeberg.org/alice/app.git"})
	if got.IssueContext != "" || got.IssueID != cfg.IssueID {
		t.Fatalf("withIssueContext = %+v, want the config unchanged", got)
	}
}
