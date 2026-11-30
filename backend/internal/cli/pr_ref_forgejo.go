package cli

// forgejo: this file is fork-only. It lets the CLI resolve Forgejo/Gitea PR
// references (/<owner>/<repo>/pulls/<n>).

import (
	"fmt"
	"net/url"
	"strconv"
	"strings"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
)

// cliForgejoPRURL recognises a Forgejo PR URL by its path shape alone, so a
// full URL works even when the shell lacks AO_FORGEJO_HOSTS: GitLab never
// uses /<owner>/<repo>/pulls/<n>, and GitHub hosts are excluded. The URL must
// be https, or http on a loopback host. It returns the canonical URL.
func cliForgejoPRURL(raw string) (string, bool) {
	u, err := url.Parse(strings.TrimSpace(raw))
	if err != nil || u.Hostname() == "" || u.User != nil || u.RawPath != "" || isCLIGitHubHost(u.Host) {
		return "", false
	}
	scheme := strings.ToLower(u.Scheme)
	if scheme != "https" && (scheme != "http" || !domain.IsLoopbackHostname(u.Hostname())) {
		return "", false
	}
	parts := strings.Split(strings.Trim(u.Path, "/"), "/")
	if len(parts) != 4 || parts[2] != "pulls" || parts[0] == "" || parts[1] == "" {
		return "", false
	}
	n, err := strconv.Atoi(parts[3])
	if err != nil || n <= 0 {
		return "", false
	}
	return forgejoPRURL(scheme+"://"+strings.ToLower(u.Host), parts[0], strings.TrimSuffix(parts[1], ".git"), n), true
}

// cliForgejoPRURLFromParts builds the PR URL for a numeric ref when host is a
// configured Forgejo/Gitea host. The configured entry sets the scheme and
// port, so a repository cloned over SSH on another port still resolves.
func cliForgejoPRURLFromParts(host, owner, repo string, number int) (string, bool) {
	h, ok := domain.LookupForgejoHost(host)
	if !ok || strings.Contains(owner, "/") {
		return "", false
	}
	return forgejoPRURL(h.BaseURL(), owner, repo, number), true
}

func forgejoPRURL(baseURL, owner, repo string, number int) string {
	return fmt.Sprintf("%s/%s/%s/pulls/%d", baseURL, owner, repo, number)
}
