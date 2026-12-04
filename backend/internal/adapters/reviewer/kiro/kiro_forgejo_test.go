package kiro

// forgejo: fork-only tests for Kiro's Forgejo review command shapes.

import (
	"regexp"
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

func TestForgejoReviewPolicy(t *testing.T) {
	patterns := shellAllowedCommands(ports.ReviewInvocation{WorkerSessionID: "w1"})
	for command, want := range map[string]bool{
		"printf '%s' 'e30=' | base64 --decode | ao review post-forgejo":       true,
		"printf '%s' 'e30=' | base64 -D | ao review post-forgejo":             true,
		"printf '%s' 'e30=' | base64 --decode | ao review post-forgejo --x":   false,
		"printf '%s' 'e30=' | base64 --decode | ao review post-forgejo; id":   false,
		"printf '%s' 'e30=' | base64 --decode | ao review post-forgejo > out": false,
		"ao review post-forgejo": false,
		// Kiro diffs with git alone, as it has no gh pr view either.
		"ao review view-forgejo https://codeberg.org/acme/app/pulls/7": false,
	} {
		allowed := false
		for _, pattern := range patterns {
			if regexp.MustCompile(pattern).MatchString(command) {
				allowed = true
			}
		}
		if allowed != want {
			t.Errorf("%q allowed = %v, want %v", command, allowed, want)
		}
	}
}
