package cli

// forgejo: fork-only test for the marked --tracker-provider lines.

import (
	"strings"
	"testing"
)

func TestSpawnTrackerProviderAcceptsForgejo(t *testing.T) {
	_, _, err := executeCLI(t, Deps{}, "spawn", "--name", "x", "--tracker-provider", "bitbucket")
	if err == nil || ExitCode(err) != 2 || !strings.Contains(err.Error(), `"forgejo"`) {
		t.Fatalf("unknown provider: err = %v (exit %d), want a usage error listing forgejo", err, ExitCode(err))
	}
	// forgejo passes flag validation; whatever fails next is not the flag.
	_, _, err = executeCLI(t, Deps{}, "spawn", "--name", "x", "--tracker-provider", "forgejo")
	if err != nil && strings.Contains(err.Error(), "--tracker-provider") {
		t.Fatalf("forgejo rejected: %v", err)
	}
}
