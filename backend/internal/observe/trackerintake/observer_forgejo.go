package trackerintake

// forgejo: this file is fork-only.

import "github.com/aoagents/agent-orchestrator/backend/internal/domain"

// forgejoRepoHost is the Host of a Forgejo TrackerRepo for a project origin:
// the listed instance's configured authority, so an SSH remote on port 2222
// maps to the web/API host. "" when the origin's host is not listed, which
// the Forgejo tracker refuses without making a request.
func forgejoRepoHost(remote string) string {
	h, ok := domain.LookupForgejoHost(hostFromRemote(remote))
	if !ok {
		return ""
	}
	return h.Authority
}
