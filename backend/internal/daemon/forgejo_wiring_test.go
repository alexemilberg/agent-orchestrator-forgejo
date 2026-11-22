package daemon

// forgejo: fork-only tests for registering the Forgejo SCM provider.

import (
	"io"
	"log/slog"
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/config"
	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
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
