package cli

// forgejo: fork-only tests for resolving Forgejo PR references.

import (
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
)

func TestCLIForgejoPRURL(t *testing.T) {
	for _, tc := range []struct {
		raw, want string
		ok        bool
	}{
		{"https://codeberg.org/Owner/Repo/pulls/42", "https://codeberg.org/Owner/Repo/pulls/42", true},
		{"https://Git.Example.com:3000/team/app.git/pulls/7/", "https://git.example.com:3000/team/app/pulls/7", true},
		// Recognised by path shape, so an unlisted self-hosted host still works.
		{"https://git.unlisted.example/o/r/pulls/1", "https://git.unlisted.example/o/r/pulls/1", true},
		{"http://localhost:3000/alice/app/pulls/2", "http://localhost:3000/alice/app/pulls/2", true},
		{"http://[::1]:3000/alice/app/pulls/2", "http://[::1]:3000/alice/app/pulls/2", true},
		{"http://codeberg.org/o/r/pulls/1", "", false}, // plain http only for loopback hosts
		{"https://github.com/o/r/pulls/1", "", false},
		{"https://gitlab.com/g/r/-/merge_requests/1", "", false},
		{"https://codeberg.org/g/s/r/pulls/1", "", false},
		{"https://codeberg.org/o/r/pulls/0", "", false},
		{"https://codeberg.org/o/r/pulls/abc", "", false},
		{"https://user@codeberg.org/o/r/pulls/1", "", false},
	} {
		got, ok := cliForgejoPRURL(tc.raw)
		if ok != tc.ok || got != tc.want {
			t.Errorf("cliForgejoPRURL(%q) = %q, %v; want %q, %v", tc.raw, got, ok, tc.want, tc.ok)
		}
	}
}

func TestCLIPRURLFromPartsForgejo(t *testing.T) {
	restore := domain.SetForgejoHostsForTest([]string{"codeberg.org", "git.example.com:3000", "http://localhost:3000"})
	defer restore()
	for _, tc := range []struct {
		host, owner, repo string
		want              string
	}{
		{"codeberg.org", "owner", "repo", "https://codeberg.org/owner/repo/pulls/5"},
		{"git.example.com:2222", "team", "app", "https://git.example.com:3000/team/app/pulls/5"}, // cloned over SSH on another port
		{"localhost:3000", "alice", "app", "http://localhost:3000/alice/app/pulls/5"},
		{"github.com", "owner", "repo", "https://github.com/owner/repo/pull/5"},
		{"gitlab.com", "group/sub", "repo", "https://gitlab.com/group/sub/repo/-/merge_requests/5"},
	} {
		if got := cliPRURLFromParts(tc.host, tc.owner, tc.repo, 5); got != tc.want {
			t.Errorf("cliPRURLFromParts(%q, %q, %q) = %q, want %q", tc.host, tc.owner, tc.repo, got, tc.want)
		}
	}
}
