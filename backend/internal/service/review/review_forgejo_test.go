package review

// forgejo: fork-only tests for Forgejo PR review references.

import (
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
)

func TestProviderFromPRURLForgejo(t *testing.T) {
	for _, tc := range []struct{ url, want string }{
		{"https://codeberg.org/o/r/pulls/3", domain.ForgejoProvider},
		{"https://github.com/o/r/pull/3", "github"},
		{"https://gitlab.com/g/r/-/merge_requests/3", "gitlab"},
		{"https://example.com/o/r", ""},
	} {
		if got := providerFromPRURL(tc.url); got != tc.want {
			t.Errorf("providerFromPRURL(%q) = %q, want %q", tc.url, got, tc.want)
		}
	}
}

func TestReviewRequestRefForgejoFallsBackToURL(t *testing.T) {
	ref, err := reviewRequestRef(domain.PullRequest{URL: "https://codeberg.org/alice/app/pulls/9", Number: 9, Repo: "alice/app"})
	if err != nil {
		t.Fatal(err)
	}
	if ref.Repo.Provider != domain.ForgejoProvider || ref.Repo.Host != "codeberg.org" || ref.Repo.Owner != "alice" || ref.Repo.Name != "app" || ref.Number != 9 {
		t.Fatalf("reviewRequestRef = %+v", ref)
	}
}
