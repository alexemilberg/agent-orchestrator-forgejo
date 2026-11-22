package session

// forgejo: fork-only tests. Forgejo has no issue tracker until phase 3, so a
// Forgejo origin must degrade to "no issue context", never to another
// provider's tracker.

import (
	"context"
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

func TestTrackerIDForIssueForgejoOriginKeepsItsProvider(t *testing.T) {
	svc := NewWithDeps(Deps{SCM: forgejoOrigin})
	id, ok := svc.trackerIDForIssue(ports.SpawnConfig{IssueID: "42"}, domain.ProjectRecord{RepoOriginURL: "https://codeberg.org/alice/app.git"})
	if !ok || id.Provider != domain.ForgejoProvider || id.Native != "alice/app#42" {
		t.Fatalf("trackerIDForIssue = %+v, %v; want a forgejo ID, not a GitHub fallback", id, ok)
	}
}

func TestWithIssueContextSkipsForgejoUntilItHasATracker(t *testing.T) {
	svc := NewWithDeps(Deps{SCM: forgejoOrigin, Tracker: trackermulti.New()})
	cfg := ports.SpawnConfig{IssueID: "42"}
	got := svc.withIssueContext(context.Background(), cfg, domain.ProjectRecord{RepoOriginURL: "https://codeberg.org/alice/app.git"})
	if got.IssueContext != "" || got.IssueID != cfg.IssueID {
		t.Fatalf("withIssueContext = %+v, want the config unchanged", got)
	}
}
