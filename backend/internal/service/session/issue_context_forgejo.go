package session

// forgejo: this file is fork-only.

import (
	"fmt"
	"net/url"
	"strconv"
	"strings"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
)

// forgejoTrackerID resolves an --issue reference to a Forgejo issue:
//
//   - an issue URL on a listed Forgejo host, http(s)://host/owner/repo/issues/N
//     (plain http only for a loopback host listed with http://);
//   - "owner/repo#N" when the project's origin is on a listed Forgejo host,
//     which then names an issue on that instance rather than on github.com.
//
// Plain numbers are left to repoForTracker, which resolves the project's
// repository through the SCM provider.
func forgejoTrackerID(issue string, project domain.ProjectRecord) (domain.TrackerID, bool) {
	if strings.Contains(issue, "://") {
		return forgejoIssueURL(issue)
	}
	hash := strings.LastIndexByte(issue, '#')
	if hash <= 0 || strings.ContainsAny(issue, " \t") {
		return domain.TrackerID{}, false
	}
	repo, num := issue[:hash], issue[hash+1:]
	if n, err := strconv.Atoi(num); err != nil || n <= 0 || strings.Count(repo, "/") != 1 {
		return domain.TrackerID{}, false
	}
	originHost, _, _, err := repoFromURL(project.RepoOriginURL)
	if err != nil {
		return domain.TrackerID{}, false
	}
	h, ok := domain.LookupForgejoHost(originHost)
	if !ok {
		return domain.TrackerID{}, false
	}
	return domain.TrackerID{Provider: domain.TrackerProviderForgejo, Native: issue, Host: h.Authority}, true
}

func forgejoIssueURL(raw string) (domain.TrackerID, bool) {
	u, err := url.Parse(raw)
	if err != nil || u.User != nil {
		return domain.TrackerID{}, false
	}
	h, ok := domain.LookupForgejoHost(u.Host)
	if !ok || !strings.EqualFold(u.Scheme, h.Scheme) {
		return domain.TrackerID{}, false
	}
	parts := strings.Split(strings.Trim(u.Path, "/"), "/")
	if len(parts) != 4 || parts[2] != "issues" || parts[0] == "" || parts[1] == "" {
		return domain.TrackerID{}, false
	}
	n, err := strconv.Atoi(parts[3])
	if err != nil || n <= 0 {
		return domain.TrackerID{}, false
	}
	return domain.TrackerID{Provider: domain.TrackerProviderForgejo, Native: fmt.Sprintf("%s/%s#%d", parts[0], parts[1], n), Host: h.Authority}, true
}

// forgejoTrackerHost is the Host of a Forgejo TrackerID: the listed
// instance's configured authority, whatever port the origin used (an SSH
// remote's port is not the web port). "" when the host is not listed.
func forgejoTrackerHost(host string) string {
	h, ok := domain.LookupForgejoHost(host)
	if !ok {
		return ""
	}
	return h.Authority
}
