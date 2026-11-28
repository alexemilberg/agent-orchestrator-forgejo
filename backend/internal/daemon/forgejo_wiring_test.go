package daemon

// forgejo: fork-only tests for registering the Forgejo SCM provider.

import (
	"context"
	"errors"
	"io"
	"log/slog"
	"strings"
	"testing"

	trackerforgejo "github.com/aoagents/agent-orchestrator/backend/internal/adapters/tracker/forgejo"
	trackermulti "github.com/aoagents/agent-orchestrator/backend/internal/adapters/tracker/multi"
	"github.com/aoagents/agent-orchestrator/backend/internal/config"
	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

func clearForgejoEnv(t *testing.T) {
	t.Helper()
	for _, name := range []string{"AO_FORGEJO_HOSTS", "AO_FORGEJO_HOST_TOKENS", "AO_FORGEJO_TOKEN", "FORGEJO_TOKEN", "GITEA_TOKEN"} {
		t.Setenv(name, "")
	}
}

func quietLogger() *slog.Logger { return slog.New(slog.NewTextHandler(io.Discard, nil)) }

func TestWithForgejoSCMProvider(t *testing.T) {
	clearForgejoEnv(t)
	if got := withForgejoSCMProvider(nil, quietLogger()); len(got) != 0 {
		t.Fatalf("without a token = %d providers, want none", len(got))
	}
	t.Setenv("AO_FORGEJO_TOKEN", "t")
	t.Setenv("AO_FORGEJO_HOST_TOKENS", "codeberg.org") // malformed: no token
	if got := withForgejoSCMProvider(nil, quietLogger()); len(got) != 0 {
		t.Fatalf("with malformed host tokens = %d providers, want none", len(got))
	}
	t.Setenv("AO_FORGEJO_HOST_TOKENS", "")
	got := withForgejoSCMProvider(nil, quietLogger())
	if len(got) != 1 || got[0].Key != domain.ForgejoProvider || got[0].Provider == nil {
		t.Fatalf("with a token = %+v", got)
	}
}

func TestNewMultiSCMProviderRoutesForgejoRemotes(t *testing.T) {
	clearForgejoEnv(t)
	t.Setenv("AO_FORGEJO_HOSTS", "git.example.com:3000")
	remotes := map[string]string{
		"git@codeberg.org:alice/app.git":          "codeberg.org",
		"ssh://git@git.example.com:2222/team/app": "git.example.com:3000",
	}

	if mp := newMultiSCMProvider(config.GitLabConfig{}, quietLogger()); mp != nil {
		for remote := range remotes {
			if repo, ok := mp.ParseRepository(remote); ok {
				t.Errorf("without a Forgejo token, %q parsed as %+v", remote, repo)
			}
		}
	}

	t.Setenv("AO_FORGEJO_TOKEN", "t")
	mp := newMultiSCMProvider(config.GitLabConfig{}, quietLogger())
	if mp == nil {
		t.Fatal("newMultiSCMProvider = nil")
	}
	for remote, host := range remotes {
		repo, ok := mp.ParseRepository(remote)
		if !ok || repo.Provider != domain.ForgejoProvider || repo.Host != host {
			t.Errorf("ParseRepository(%q) = %+v, %v; want forgejo on %s", remote, repo, ok, host)
		}
	}
	if repo, ok := mp.ParseRepository("https://github.com/alice/app.git"); !ok || repo.Provider != "github" {
		t.Errorf("GitHub remote = %+v, %v", repo, ok)
	}
}

func TestNewMultiSCMMergerRoutesForgejo(t *testing.T) {
	clearForgejoEnv(t)
	// An invalid PR number fails inside the Forgejo adapter before any
	// request, so the error tells whether the merger reached it.
	request := ports.SCMMergeRequest{
		PR:              ports.SCMPRRef{Repo: ports.SCMRepo{Provider: domain.ForgejoProvider, Host: "codeberg.org", Owner: "alice", Name: "app", Repo: "alice/app"}},
		ExpectedHeadSHA: "42c4fa450ebbfec3e978781fc1fe0509d62bca64",
		Method:          ports.SCMMergeSquash,
	}
	if m := newMultiSCMMerger(config.GitLabConfig{}, quietLogger()); m != nil {
		if _, err := m.MergePullRequest(context.Background(), request); err == nil || !strings.Contains(err.Error(), "unknown provider") {
			t.Errorf("without a Forgejo token: err = %v, want unknown provider", err)
		}
	}

	t.Setenv("AO_FORGEJO_TOKEN", "t")
	m := newMultiSCMMerger(config.GitLabConfig{}, quietLogger())
	if m == nil {
		t.Fatal("newMultiSCMMerger = nil with a Forgejo token")
	}
	if _, err := m.MergePullRequest(context.Background(), request); err == nil || !strings.Contains(err.Error(), "forgejo scm: invalid pull request reference") {
		t.Errorf("with a Forgejo token: err = %v, want the Forgejo adapter's validation error", err)
	}
}

func TestNewMultiSCMProviderRoutesForgejoHeadChecks(t *testing.T) {
	clearForgejoEnv(t)
	t.Setenv("AO_FORGEJO_TOKEN", "t")
	mp := newMultiSCMProvider(config.GitLabConfig{}, quietLogger())
	if mp == nil {
		t.Fatal("newMultiSCMProvider = nil")
	}
	repo := ports.SCMRepo{Provider: domain.ForgejoProvider, Host: "codeberg.org", Owner: "alice", Name: "app", Repo: "alice/app"}
	// An invalid SHA fails inside the Forgejo adapter before any request;
	// an unrouted provider would report the capability as unsupported.
	_, err := mp.HeadChecks(context.Background(), repo, "not-a-sha")
	if err == nil || errors.Is(err, ports.ErrSCMUnsupported) || !strings.Contains(err.Error(), "forgejo scm: invalid head sha") {
		t.Errorf("HeadChecks err = %v, want the Forgejo adapter's validation error", err)
	}
}

func TestNewMultiTrackerRoutesForgejo(t *testing.T) {
	clearForgejoEnv(t)
	t.Setenv("AO_GITHUB_TOKEN", "x") // keep the GitHub tracker from probing the gh CLI
	id := domain.TrackerID{Provider: domain.TrackerProviderForgejo, Native: "not-a-native-id", Host: "codeberg.org"}

	if tr := newMultiTracker(config.GitLabConfig{}, quietLogger()); tr != nil {
		if _, err := tr.Get(context.Background(), id); !errors.Is(err, trackermulti.ErrUnknownProvider) {
			t.Errorf("without a Forgejo token: err = %v, want ErrUnknownProvider", err)
		}
	}

	t.Setenv("AO_FORGEJO_TOKEN", "t")
	tr := newMultiTracker(config.GitLabConfig{}, quietLogger())
	if tr == nil {
		t.Fatal("newMultiTracker = nil with a Forgejo token")
	}
	// A malformed native id fails inside the Forgejo adapter before any request.
	if _, err := tr.Get(context.Background(), id); !errors.Is(err, trackerforgejo.ErrBadID) {
		t.Errorf("with a Forgejo token: err = %v, want the Forgejo adapter's ErrBadID", err)
	}
}
