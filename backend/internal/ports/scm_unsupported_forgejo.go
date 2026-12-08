package ports

// forgejo: this file is fork-only. It lets a provider say why it cannot do
// an action, so the API and CLI can show that instead of a generic message.

import "github.com/aoagents/agent-orchestrator/backend/internal/errors"

// SCMUnsupportedError is ErrSCMUnsupported with a reason a person can act on,
// such as "Forgejo has no API to resolve review conversations; resolve them
// on Forgejo". errors.Is(err, ErrSCMUnsupported) is true for it.
type SCMUnsupportedError struct {
	Reason string
}

func (e *SCMUnsupportedError) Error() string {
	if e.Reason == "" {
		return ErrSCMUnsupported.Error()
	}
	return ErrSCMUnsupported.Error() + ": " + e.Reason
}

// Is makes errors.Is(err, ErrSCMUnsupported) true.
func (e *SCMUnsupportedError) Is(target error) bool { return target == ErrSCMUnsupported }

// SCMUnsupportedReason returns the reason carried by an SCMUnsupportedError
// in err's chain, or "" when there is none.
func SCMUnsupportedReason(err error) string {
	var unsupported *SCMUnsupportedError
	if errors.As(err, &unsupported) {
		return unsupported.Reason
	}
	return ""
}
