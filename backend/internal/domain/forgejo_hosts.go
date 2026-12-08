package domain

// forgejo: this file is fork-only. It decides which hosts are Forgejo/Gitea
// instances so RepositoryProvider routes them to the forgejo provider instead
// of falling through to GitLab, and where each instance's web UI and API live.

import (
	"net"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync"

	"github.com/aoagents/agent-orchestrator/backend/internal/errors"
)

// ForgejoProvider is the provider key for Forgejo and Gitea hosts.
const ForgejoProvider = "forgejo"

// ForgejoHostsEnv lists the Forgejo/Gitea hosts AO trusts, comma-separated.
// Each entry is the web/API authority ("host" or "host:port"), optionally
// prefixed with https:// or, for loopback hosts only, http://. Remotes are
// matched on hostname, because a Forgejo server usually serves SSH on a
// different port than its web UI.
const ForgejoHostsEnv = "AO_FORGEJO_HOSTS"

// defaultForgejoHosts are public Forgejo instances that are always recognised.
var defaultForgejoHosts = []string{"codeberg.org"}

// ErrInvalidForgejoHost reports an AO_FORGEJO_HOSTS entry AO cannot use.
var ErrInvalidForgejoHost = errors.New("invalid Forgejo host entry")

// ForgejoHost is one configured Forgejo/Gitea instance.
type ForgejoHost struct {
	// Hostname is the lowercased hostname remotes and URLs are matched on.
	Hostname string
	// Authority is the web UI and API host[:port], as configured.
	Authority string
	// Scheme is "https", or "http" for a loopback host.
	Scheme string
}

// BaseURL is the instance's web root, e.g. "https://codeberg.org".
func (h ForgejoHost) BaseURL() string {
	return h.Scheme + "://" + h.Authority
}

// ParseForgejoHostEntry validates one AO_FORGEJO_HOSTS entry. The scheme
// defaults to https; plain http is accepted only for localhost, 127.0.0.1 and
// [::1], so a token sent over http never leaves the machine.
func ParseForgejoHostEntry(raw string) (ForgejoHost, error) {
	entry := strings.TrimRight(strings.ToLower(strings.TrimSpace(raw)), "/")
	scheme := "https"
	if s, rest, ok := strings.Cut(entry, "://"); ok {
		scheme, entry = s, rest
	}
	if scheme != "https" && scheme != "http" {
		return ForgejoHost{}, errors.Errorf("%w %q: scheme must be https", ErrInvalidForgejoHost, raw)
	}
	u, err := url.Parse(scheme + "://" + entry)
	if entry == "" || strings.HasSuffix(entry, ":") || err != nil || u.Host != entry || u.Hostname() == "" || u.User != nil {
		return ForgejoHost{}, errors.Errorf("%w %q: expected host or host:port", ErrInvalidForgejoHost, raw)
	}
	if p := u.Port(); p != "" {
		if n, err := strconv.Atoi(p); err != nil || n < 1 || n > 65535 {
			return ForgejoHost{}, errors.Errorf("%w %q: invalid port", ErrInvalidForgejoHost, raw)
		}
	}
	if scheme == "http" && !IsLoopbackHostname(u.Hostname()) {
		return ForgejoHost{}, errors.Errorf("%w %q: plain http is only allowed for localhost, 127.0.0.1 and [::1]", ErrInvalidForgejoHost, raw)
	}
	return ForgejoHost{Hostname: u.Hostname(), Authority: u.Host, Scheme: scheme}, nil
}

// IsLoopbackHostname reports whether hostname is localhost, 127.0.0.1 or ::1.
func IsLoopbackHostname(hostname string) bool {
	switch strings.ToLower(strings.TrimSuffix(strings.TrimPrefix(hostname, "["), "]")) {
	case "localhost", "127.0.0.1", "::1":
		return true
	}
	return false
}

// ForgejoHostsFromEnv returns the raw AO_FORGEJO_HOSTS entries, lowercased
// and trimmed, followed by the built-in defaults, without duplicates.
func ForgejoHostsFromEnv() []string {
	var out []string
	seen := map[string]bool{}
	add := func(h string) {
		h = strings.TrimRight(strings.ToLower(strings.TrimSpace(h)), "/")
		if h == "" || seen[h] {
			return
		}
		seen[h] = true
		out = append(out, h)
	}
	for _, h := range strings.Split(os.Getenv(ForgejoHostsEnv), ",") {
		add(h)
	}
	for _, h := range defaultForgejoHosts {
		add(h)
	}
	return out
}

// ForgejoHostEntriesFromEnv parses AO_FORGEJO_HOSTS plus the defaults.
// Invalid entries are returned in rejected and are not trusted. When a
// hostname is listed more than once, its first valid entry wins.
func ForgejoHostEntriesFromEnv() (hosts []ForgejoHost, rejected []string) {
	return ParseForgejoHostEntries(ForgejoHostsFromEnv())
}

// ParseForgejoHostEntries parses entries as ForgejoHostEntriesFromEnv does.
func ParseForgejoHostEntries(entries []string) (hosts []ForgejoHost, rejected []string) {
	seen := map[string]bool{}
	for _, e := range entries {
		h, err := ParseForgejoHostEntry(e)
		if err != nil {
			rejected = append(rejected, e)
			continue
		}
		if seen[h.Hostname] {
			continue
		}
		seen[h.Hostname] = true
		hosts = append(hosts, h)
	}
	return hosts, rejected
}

var (
	forgejoHostsOnce sync.Once
	forgejoHostsMu   sync.RWMutex
	forgejoHosts     map[string]ForgejoHost
)

func loadForgejoHosts() {
	forgejoHostsOnce.Do(func() {
		hosts, _ := ForgejoHostEntriesFromEnv()
		forgejoHostsMu.Lock()
		forgejoHosts = forgejoHostIndex(hosts)
		forgejoHostsMu.Unlock()
	})
}

func forgejoHostIndex(hosts []ForgejoHost) map[string]ForgejoHost {
	index := make(map[string]ForgejoHost, len(hosts))
	for _, h := range hosts {
		index[h.Hostname] = h
	}
	return index
}

// ForgejoHostname reduces a host ("Host", "host:port", "[::1]:3000",
// "https://host:port/") to its lowercased hostname.
func ForgejoHostname(host string) string {
	host = strings.ToLower(strings.TrimSpace(host))
	if scheme, rest, ok := strings.Cut(host, "://"); ok && (scheme == "http" || scheme == "https") {
		host = rest
	}
	host = strings.TrimRight(host, "/")
	if hostname, _, err := net.SplitHostPort(host); err == nil {
		host = hostname
	}
	return strings.TrimSuffix(strings.TrimPrefix(host, "["), "]")
}

// LookupForgejoHost returns the configured Forgejo/Gitea instance for host,
// matched on hostname, so an SSH remote's port does not matter.
func LookupForgejoHost(host string) (ForgejoHost, bool) {
	loadForgejoHosts()
	name := ForgejoHostname(host)
	if name == "" {
		return ForgejoHost{}, false
	}
	forgejoHostsMu.RLock()
	defer forgejoHostsMu.RUnlock()
	h, ok := forgejoHosts[name]
	return h, ok
}

// IsForgejoHost reports whether host (optionally with a port) is a configured
// Forgejo/Gitea instance.
func IsForgejoHost(host string) bool {
	_, ok := LookupForgejoHost(host)
	return ok
}

// SetForgejoHostsForTest replaces the recognised hosts with the valid entries
// among entries and returns a restore function. Only tests call it.
func SetForgejoHostsForTest(entries []string) func() {
	loadForgejoHosts()
	hosts, _ := ParseForgejoHostEntries(entries)
	forgejoHostsMu.Lock()
	previous := forgejoHosts
	forgejoHosts = forgejoHostIndex(hosts)
	forgejoHostsMu.Unlock()
	return func() {
		forgejoHostsMu.Lock()
		forgejoHosts = previous
		forgejoHostsMu.Unlock()
	}
}
