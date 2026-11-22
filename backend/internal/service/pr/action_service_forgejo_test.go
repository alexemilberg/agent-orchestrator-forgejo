package pr

// forgejo: fork-only tests for the marked line in mapResolveError.

import (
	"errors"
	"fmt"
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

func TestMapResolveErrorReportsUnsupportedProviders(t *testing.T) {
	err := mapResolveError(&ports.SCMUnsupportedError{Reason: "no resolve API"})
	if !errors.Is(err, ErrUnsupported) {
		t.Fatalf("err = %v, want ErrUnsupported", err)
	}
	if got := ports.SCMUnsupportedReason(err); got != "no resolve API" {
		t.Errorf("reason = %q, want it kept", got)
	}
	if err := mapResolveError(fmt.Errorf("%w: plain", ports.ErrSCMUnsupported)); !errors.Is(err, ErrUnsupported) {
		t.Errorf("plain unsupported: err = %v, want ErrUnsupported", err)
	}
	if err := mapResolveError(errors.New("boom")); errors.Is(err, ErrUnsupported) || errors.Is(err, ErrPRNotFound) {
		t.Errorf("other errors: err = %v, want unmapped", err)
	}
}
