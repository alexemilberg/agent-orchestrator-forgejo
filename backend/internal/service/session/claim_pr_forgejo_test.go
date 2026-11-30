package session

// forgejo: fork-only tests for claiming Forgejo PR URLs.

import (
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

func TestScmRepoForClaimForgejo(t *testing.T) {
	restore := domain.SetForgejoHostsForTest([]string{"codeberg.org", "git.example.com:3000", "http://localhost:3000", "https://127.0.0.1:3443"})
	defer restore()
	for _, tc := range []struct {
		url  string
		want ports.SCMRepo
	}{
		{"https://codeberg.org/Owner/Repo/pulls/12", ports.SCMRepo{Provider: domain.ForgejoProvider, Host: "codeberg.org", Owner: "Owner", Name: "Repo", Repo: "Owner/Repo"}},
		{"https://git.example.com:3000/team/app/pulls/3", ports.SCMRepo{Provider: domain.ForgejoProvider, Host: "git.example.com:3000", Owner: "team", Name: "app", Repo: "team/app"}},
		{"http://localhost:3000/alice/app/pulls/4", ports.SCMRepo{Provider: domain.ForgejoProvider, Host: "localhost:3000", Owner: "alice", Name: "app", Repo: "alice/app"}},
	} {
		got, err := scmRepoForClaim(tc.url)
		if err != nil || got != tc.want {
			t.Errorf("scmRepoForClaim(%q) = %+v, %v; want %+v", tc.url, got, err, tc.want)
		}
		if _, _, _, n, err := parsePRURL(tc.url); err != nil || n <= 0 {
			t.Errorf("parsePRURL(%q) number = %d, %v", tc.url, n, err)
		}
	}
	for _, raw := range []string{
		"https://codeberg.org/o/r/pulls/0",
		"https://codeberg.org/o/r/pulls/x",
		"https://codeberg.org/g/s/r/pulls/1",
		"https://codeberg.org/o/r/pull/1",
		"http://codeberg.org/o/r/pulls/1",
		"http://127.0.0.1:3443/o/r/pulls/1", // loopback, but configured for https
		"http://localhost:3000/o/r/-/merge_requests/1",
		"https://git.unlisted.example/o/r/pulls/1",
	} {
		if _, err := scmRepoForClaim(raw); err == nil {
			t.Errorf("scmRepoForClaim(%q) succeeded, want error", raw)
		}
	}
}
