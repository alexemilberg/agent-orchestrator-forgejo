package trackerintake

// forgejo: fork-only tests for the marked lines in trackerRepo and
// repoHostFromOrigin.

import (
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
)

func TestTrackerRepoForgejo(t *testing.T) {
	t.Cleanup(domain.SetForgejoHostsForTest([]string{"codeberg.org", "git.example.com:3000", "http://localhost:3300"}))
	enabled := domain.TrackerIntakeConfig{Enabled: true, Assignee: "alice"}
	fj := func(native, host string) domain.TrackerRepo {
		return domain.TrackerRepo{Provider: domain.TrackerProviderForgejo, Native: native, Host: host}
	}
	for _, tc := range []struct {
		origin string
		cfg    domain.TrackerIntakeConfig
		want   domain.TrackerRepo
	}{
		{"https://codeberg.org/alice/app.git", enabled, fj("alice/app", "codeberg.org")},
		{"git@codeberg.org:alice/app.git", enabled, fj("alice/app", "codeberg.org")},
		{"ssh://git@git.example.com:2222/team/app.git", enabled, fj("team/app", "git.example.com:3000")},
		{"http://localhost:3300/aoadmin/demo.git", enabled, fj("aoadmin/demo", "localhost:3300")},
		// An explicit repo wins; the host still comes from the origin.
		{"https://codeberg.org/alice/app.git", domain.TrackerIntakeConfig{Enabled: true, Assignee: "alice", Repo: "alice/other"}, fj("alice/other", "codeberg.org")},
	} {
		got, ok := trackerRepo(domain.ProjectRecord{RepoOriginURL: tc.origin}, tc.cfg)
		if !ok || got != tc.want {
			t.Errorf("trackerRepo(%q) = %+v, %v; want %+v", tc.origin, got, ok, tc.want)
		}
	}
}

func TestCanonicalIssueIDForgejoKeepsTheInstance(t *testing.T) {
	got := CanonicalIssueID(domain.TrackerID{Provider: domain.TrackerProviderForgejo, Native: "alice/app#7", Host: "git.example.com:3000"})
	if got != "forgejo:alice/app#7@git.example.com:3000" {
		t.Errorf("CanonicalIssueID = %q", got)
	}
}
