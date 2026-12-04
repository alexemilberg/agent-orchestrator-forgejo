package session

// forgejo: this file is fork-only.

import (
	"fmt"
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

// forgejoClaimPRURL builds the canonical PR URL when host is a listed
// Forgejo/Gitea host: <scheme>://<authority>/owner/repo/pulls/N, with the
// scheme and authority taken from the configured entry. A numeric ref
// resolved against an SSH origin (ssh://git@host:2222/...) therefore gets the
// web port, not the SSH port, and a PR URL keeps the form parsePRURL accepts.
func forgejoClaimPRURL(host, owner, repo string, number int) (string, bool) {
	h, ok := domain.LookupForgejoHost(host)
	if !ok {
		return "", false
	}
	return fmt.Sprintf("%s/%s/%s/pulls/%d", h.BaseURL(), owner, repo, number), true
}

// sameForgejoInstance reports whether a and b ("host" or "host:port") are the
// same listed Forgejo/Gitea instance. Instances are matched on hostname, as
// remotes are: the origin's port is usually SSH, the PR URL's is the web port.
func sameForgejoInstance(a, b string) bool {
	ha, ok := domain.LookupForgejoHost(a)
	if !ok {
		return false
	}
	hb, ok := domain.LookupForgejoHost(b)
	return ok && ha.Hostname == hb.Hostname
}
