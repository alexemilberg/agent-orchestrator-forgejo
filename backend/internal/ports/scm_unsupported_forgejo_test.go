package ports

// forgejo: fork-only tests.

import (
	"errors"
	"fmt"
	"testing"
)

func TestSCMUnsupportedError(t *testing.T) {
	err := fmt.Errorf("wrapped: %w", &SCMUnsupportedError{Reason: "why"})
	if !errors.Is(err, ErrSCMUnsupported) {
		t.Error("errors.Is(ErrSCMUnsupported) = false")
	}
	if got := SCMUnsupportedReason(err); got != "why" {
		t.Errorf("reason = %q", got)
	}
	if got := err.Error(); got != "wrapped: scm: unsupported operation: why" {
		t.Errorf("Error() = %q", got)
	}
	if got := SCMUnsupportedReason(ErrSCMUnsupported); got != "" {
		t.Errorf("reason of the plain sentinel = %q", got)
	}
}
