package review

// forgejo: fork-only tests for the reviewer prompt on Forgejo PRs.

import (
	"strings"
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

const (
	forgejoPR = "https://codeberg.org/acme/app/pulls/7"
	githubPR  = "https://github.com/acme/app/pull/7"
)

func forgejoSpec(harness domain.ReviewerHarness, urls ...string) LaunchSpec {
	spec := LaunchSpec{WorkerID: "mer-1", RunID: "run-1", PRURL: urls[0], TargetSHA: "42c4fa450ebbfec3e978781fc1fe0509d62bca64", Harness: harness}
	if len(urls) > 1 {
		for i, u := range urls {
			spec.ReviewQueue = append(spec.ReviewQueue, ports.ReviewTask{RunID: "run-" + string(rune('1'+i)), PRURL: u, TargetSHA: spec.TargetSHA})
		}
	}
	return spec
}

func TestForgejoReviewPromptPostsWithAO(t *testing.T) {
	t.Cleanup(domain.SetForgejoHostsForTest([]string{"codeberg.org"}))
	for _, harness := range []domain.ReviewerHarness{domain.ReviewerClaudeCode, domain.ReviewerKiro, domain.ReviewerOpenCodeV2, domain.ReviewerCodex} {
		t.Run(string(harness), func(t *testing.T) {
			prompt, _ := reviewTexts(forgejoSpec(harness, forgejoPR))
			for _, banned := range []string{"gh api", "ao review post-github", `"endpoint":`} {
				if strings.Contains(prompt, banned) {
					t.Errorf("Forgejo prompt still says %q:\n%s", banned, prompt)
				}
			}
			wants := []string{ports.ReviewPostForgejoCommand, `{"pr":"<PR URL from the queue>","review":{"event":"COMMENT"`, "side LEFT"}
			if harness == domain.ReviewerKiro {
				// Kiro's shell runs git only, so it diffs from the target branch.
				wants = append(wants, "origin/<target branch>...<head-commit-from-queue>")
				if strings.Contains(prompt, ports.ReviewViewForgejoCommand) {
					t.Errorf("Kiro prompt names a command its shell refuses:\n%s", prompt)
				}
			} else {
				wants = append(wants, ports.ReviewViewForgejoCommand, "mergeBase")
			}
			for _, want := range wants {
				if !strings.Contains(prompt, want) {
					t.Errorf("Forgejo prompt lacks %q:\n%s", want, prompt)
				}
			}
			// The record command is unchanged.
			if !strings.Contains(prompt, "ao review submit --session mer-1 --run <run-id>") {
				t.Errorf("Forgejo prompt lost the submit command:\n%s", prompt)
			}
		})
	}
}

func TestForgejoReviewPromptClaudeHeredoc(t *testing.T) {
	t.Cleanup(domain.SetForgejoHostsForTest([]string{"codeberg.org"}))
	prompt, _ := reviewTexts(forgejoSpec(domain.ReviewerClaudeCode, forgejoPR))
	want := ports.ReviewPostForgejoCommand + " <<'" + ports.ReviewSubmitHeredocDelimiter + "'\n" + forgejoReviewPayload + "\n" + ports.ReviewSubmitHeredocDelimiter
	if !strings.Contains(prompt, want) {
		t.Errorf("prompt lacks the heredoc post:\n%s", prompt)
	}
}

func TestGitHubReviewPromptIsUnchanged(t *testing.T) {
	t.Cleanup(domain.SetForgejoHostsForTest([]string{"codeberg.org"}))
	for _, harness := range []domain.ReviewerHarness{domain.ReviewerClaudeCode, domain.ReviewerKiro, domain.ReviewerOpenCodeV2, domain.ReviewerCodex} {
		spec := forgejoSpec(harness, githubPR)
		post, record, rules := reviewSubmitExamples(spec)
		gotPost, gotRules := forgejoReviewExamples(spec, post, rules)
		if gotPost != post || gotRules != rules {
			t.Errorf("%s: GitHub examples changed:\n%s\n%s", harness, gotPost, gotRules)
		}
		if strings.Contains(post+record+rules, "forgejo") {
			t.Errorf("%s: GitHub examples mention Forgejo", harness)
		}
	}
}

func TestMixedReviewQueueKeepsGitHubAndExplainsForgejo(t *testing.T) {
	t.Cleanup(domain.SetForgejoHostsForTest([]string{"codeberg.org"}))
	prompt, _ := reviewTexts(forgejoSpec(domain.ReviewerCodex, githubPR, forgejoPR))
	for _, want := range []string{"gh api --method POST", forgejoMixedNotes} {
		if !strings.Contains(prompt, want) {
			t.Errorf("mixed prompt lacks %q:\n%s", want, prompt)
		}
	}
}

func TestForgejoReviewQueueNeedsAListedHost(t *testing.T) {
	t.Cleanup(domain.SetForgejoHostsForTest(nil))
	// codeberg.org is always listed; an unlisted host with a /pulls/ path is not Forgejo.
	prompt, _ := reviewTexts(forgejoSpec(domain.ReviewerCodex, "https://git.example.com/acme/app/pulls/7"))
	if strings.Contains(prompt, ports.ReviewPostForgejoCommand) {
		t.Errorf("unlisted host got the Forgejo prompt:\n%s", prompt)
	}
}
