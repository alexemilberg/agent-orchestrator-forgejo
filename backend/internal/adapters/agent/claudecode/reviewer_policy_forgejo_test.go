package claudecode

// forgejo: fork-only tests for the Forgejo review POST in the reviewer policy.

import (
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

func TestReviewerSubmitCommandAllowsTheForgejoPost(t *testing.T) {
	const review = `{"pr":"https://codeberg.org/acme/app/pulls/7","review":{"event":"COMMENT","body":"it's fine"}}`
	heredoc := "<<'" + ports.ReviewSubmitHeredocDelimiter + "'\n" + review + "\n" + ports.ReviewSubmitHeredocDelimiter
	for _, command := range []string{
		"ao review post-forgejo " + heredoc,
		`printf '%s' '{"pr":"https://codeberg.org/acme/app/pulls/7","review":{"event":"COMMENT","body":"it'\''s fine"}}' | ao review post-forgejo`,
	} {
		if !ReviewerSubmitCommandAllowed(command, "mer-1") {
			t.Errorf("refused %q", command)
		}
	}
	for _, command := range []string{
		"ao review post-forgejo --extra " + heredoc,
		"ao review post-forgejo > out.txt " + heredoc,
		`printf '%s' '{}' | ao review post-forgejo; rm -rf .`,
		`printf '%s' '{}' | ao review post-forgejo | tee out`,
		"ao review post-forgejo",
	} {
		if ReviewerSubmitCommandAllowed(command, "mer-1") {
			t.Errorf("allowed %q", command)
		}
	}
}

func TestReviewerAllowedToolsReadForgejoPRs(t *testing.T) {
	for _, tool := range ReviewerAllowedTools {
		if tool == "Bash(ao review view-forgejo:*)" {
			return
		}
	}
	t.Errorf("ReviewerAllowedTools = %v, want view-forgejo", ReviewerAllowedTools)
}
