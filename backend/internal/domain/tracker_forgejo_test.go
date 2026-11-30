package domain

// forgejo: fork-only tests for the marked lines in tracker.go.

import "testing"

func TestInferTrackerProviderForgejo(t *testing.T) {
	t.Cleanup(SetForgejoHostsForTest([]string{"codeberg.org", "git.example.com:3000", "http://localhost:3300"}))
	for remote, want := range map[string]TrackerProvider{
		"https://codeberg.org/alice/app.git":          TrackerProviderForgejo,
		"git@codeberg.org:alice/app.git":              TrackerProviderForgejo,
		"ssh://git@git.example.com:2222/team/app.git": TrackerProviderForgejo, // SSH port differs from the web port
		"http://localhost:3300/aoadmin/demo.git":      TrackerProviderForgejo,
		"https://github.com/alice/app":                TrackerProviderGitHub,
		"https://gitlab.example.org/group/app":        TrackerProviderGitLab, // unlisted hosts keep the GitLab fallback
	} {
		if got := InferTrackerProvider(remote); got != want {
			t.Errorf("InferTrackerProvider(%q) = %q, want %q", remote, got, want)
		}
	}
}

func TestTrackerIntakeConfigAcceptsForgejo(t *testing.T) {
	cfg := TrackerIntakeConfig{Enabled: true, Provider: TrackerProviderForgejo, Assignee: "alice"}
	if err := cfg.Validate(); err != nil {
		t.Errorf("Validate(forgejo) = %v", err)
	}
	cfg.Provider = "bitbucket"
	if err := cfg.Validate(); err == nil {
		t.Error("Validate accepted an unknown provider")
	}
}
