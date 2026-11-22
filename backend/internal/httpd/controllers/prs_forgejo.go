package controllers

// forgejo: this file is fork-only.

import "github.com/aoagents/agent-orchestrator/backend/internal/ports"

// defaultUnsupportedMessage is upstream's SCM_UNSUPPORTED message.
const defaultUnsupportedMessage = "The PR's SCM provider does not support this action"

// unsupportedMessage is the SCM_UNSUPPORTED message: the provider's reason
// when it gives one (ports.SCMUnsupportedError), else upstream's generic text.
func unsupportedMessage(err error) string {
	if reason := ports.SCMUnsupportedReason(err); reason != "" {
		return reason
	}
	return defaultUnsupportedMessage
}
