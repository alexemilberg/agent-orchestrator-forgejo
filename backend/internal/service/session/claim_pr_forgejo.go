package session

// forgejo: this file is fork-only.

import (
	"net/url"
	"strings"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
)

// isForgejoLoopbackHTTP reports whether u is a plain-http URL on a configured
// loopback Forgejo host, the one case where a PR may be claimed without https.
func isForgejoLoopbackHTTP(u *url.URL) bool {
	if !strings.EqualFold(u.Scheme, "http") || !domain.IsLoopbackHostname(u.Hostname()) {
		return false
	}
	h, ok := domain.LookupForgejoHost(u.Host)
	return ok && h.Scheme == "http"
}
