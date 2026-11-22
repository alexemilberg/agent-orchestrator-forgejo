package forgejo

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"net/url"
	"os"
	"regexp"
	"strings"
	"sync"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

// ErrHostNotAllowed is returned for a host that is not a listed Forgejo
// host. No request is made to it.
var ErrHostNotAllowed = errors.New("forgejo scm: host not in AO_FORGEJO_HOSTS")

// ProviderOptions configures the Forgejo SCM provider.
type ProviderOptions struct {
	// Hosts are the instances the provider may talk to. An http host that is
	// not loopback is dropped.
	Hosts []domain.ForgejoHost
	// Token is the default token for every host without a HostTokens entry.
	Token TokenSource
	// HostTokens overrides Token per host; keys are matched on hostname.
	HostTokens map[string]TokenSource
	HTTPClient *http.Client
	UserAgent  string
	Logger     *slog.Logger
	// Clock supplies observation times and the conflict delay. Nil uses time.Now.
	Clock func() time.Time
}

// Provider implements scm.Provider for Forgejo and Gitea hosts, with one
// lazily created client per host.
type Provider struct {
	logger     *slog.Logger
	hosts      map[string]domain.ForgejoHost
	token      TokenSource
	hostTokens map[string]TokenSource
	httpClient *http.Client
	userAgent  string
	now        func() time.Time

	// prCache holds PRs from ListPRsByRepo for FetchPullRequests in the same
	// cycle; reviewCache holds reviews from FetchPullRequests for
	// FetchReviewThreads.
	prCache     *ttlCache[apiPullRequest]
	reviewCache *ttlCache[[]apiReview]
	// threadMemo holds each PR's last review-thread observation, reused
	// while nothing about the PR's reviews changed and no thread is open.
	threadMemo *ttlCache[threadMemoEntry]

	// unmergeableSince records when a PR head was first seen with
	// mergeable=false, for the conflict delay.
	unmergeableMu    sync.Mutex
	unmergeableSince map[string]time.Time

	clientsMu sync.Mutex
	clients   map[string]*Client

	identityMu sync.Mutex
	identities map[string]ports.SCMIdentity
}

// NewProvider creates a provider for opts.Hosts.
func NewProvider(opts ProviderOptions) *Provider {
	logger := opts.Logger
	if logger == nil {
		logger = slog.Default()
	}
	hosts := make(map[string]domain.ForgejoHost, len(opts.Hosts))
	for _, h := range opts.Hosts {
		if h.Hostname == "" || h.Authority == "" {
			continue
		}
		if h.Scheme != "https" && (h.Scheme != "http" || !domain.IsLoopbackHostname(h.Hostname)) {
			logger.Warn("forgejo scm: ignoring host without https", "host", h.Authority)
			continue
		}
		if _, dup := hosts[h.Hostname]; !dup {
			hosts[h.Hostname] = h
		}
	}
	hostTokens := make(map[string]TokenSource, len(opts.HostTokens))
	for host, src := range opts.HostTokens {
		if name := domain.ForgejoHostname(host); name != "" && src != nil {
			hostTokens[name] = src
		}
	}
	now := opts.Clock
	if now == nil {
		now = time.Now
	}
	return &Provider{
		logger:           logger,
		hosts:            hosts,
		token:            opts.Token,
		hostTokens:       hostTokens,
		httpClient:       opts.HTTPClient,
		userAgent:        opts.UserAgent,
		now:              now,
		prCache:          newTTLCache[apiPullRequest](cacheTTL, now),
		reviewCache:      newTTLCache[[]apiReview](cacheTTL, now),
		threadMemo:       newTTLCache[threadMemoEntry](threadMemoTTL, now),
		unmergeableSince: map[string]time.Time{},
		clients:          map[string]*Client{},
		identities:       map[string]ports.SCMIdentity{},
	}
}

// NewProviderFromEnv builds the provider from AO_FORGEJO_HOSTS,
// AO_FORGEJO_HOST_TOKENS and the default token variables. It returns
// ErrNoToken when no token is configured, so callers can leave Forgejo
// unregistered.
func NewProviderFromEnv(logger *slog.Logger) (*Provider, error) {
	if logger == nil {
		logger = slog.Default()
	}
	hosts, rejected := domain.ForgejoHostEntriesFromEnv()
	for _, entry := range rejected {
		logger.Warn("forgejo scm: ignoring invalid host entry", "env", domain.ForgejoHostsEnv, "entry", entry)
	}
	listed := make(map[string]bool, len(hosts))
	for _, h := range hosts {
		listed[h.Hostname] = true
	}
	raw, err := ParseHostTokens(os.Getenv(HostTokensEnv))
	if err != nil {
		return nil, err
	}
	hostTokens := make(map[string]TokenSource, len(raw))
	for host, tok := range raw {
		if !listed[host] {
			logger.Warn("forgejo scm: ignoring token for a host not in "+domain.ForgejoHostsEnv, "env", HostTokensEnv, "host", host)
			continue
		}
		hostTokens[host] = StaticTokenSource(tok)
	}
	p := NewProvider(ProviderOptions{Hosts: hosts, Token: EnvTokenSource{}, HostTokens: hostTokens, Logger: logger})
	ok, err := p.SCMCredentialsAvailable(context.Background())
	if err != nil {
		return nil, err
	}
	if !ok {
		return nil, ErrNoToken
	}
	return p, nil
}

func (p *Provider) hostFor(host string) (domain.ForgejoHost, bool) {
	h, ok := p.hosts[domain.ForgejoHostname(host)]
	return h, ok
}

// clientFor returns the client for host's instance, or ErrHostNotAllowed.
func (p *Provider) clientFor(host string) (*Client, error) {
	h, ok := p.hostFor(host)
	if !ok {
		return nil, fmt.Errorf("%w: %q", ErrHostNotAllowed, host)
	}
	p.clientsMu.Lock()
	defer p.clientsMu.Unlock()
	if c, ok := p.clients[h.Hostname]; ok {
		return c, nil
	}
	tokens := p.token
	if src, ok := p.hostTokens[h.Hostname]; ok {
		tokens = src
	}
	c, err := NewClient(ClientOptions{HTTPClient: p.httpClient, Token: tokens, BaseURL: h.BaseURL(), UserAgent: p.userAgent, Clock: p.now})
	if err != nil {
		return nil, err
	}
	p.clients[h.Hostname] = c
	return c, nil
}

// scpRemoteRe matches scp-style remotes such as git@codeberg.org:owner/repo.git.
var scpRemoteRe = regexp.MustCompile(`^[A-Za-z0-9._-]+@([^:/\[\]]+):(.+)$`)

// ParseRepository parses a git remote on a listed Forgejo host. The
// returned Host is the configured authority, not the remote's port, so an
// SSH remote on port 2222 maps to the instance's web/API host. Forgejo
// repositories are always owner/repo.
func (p *Provider) ParseRepository(remote string) (ports.SCMRepo, bool) {
	host, path, ok := splitRemote(strings.TrimSpace(remote))
	if !ok {
		return ports.SCMRepo{}, false
	}
	h, ok := p.hostFor(host)
	if !ok {
		return ports.SCMRepo{}, false
	}
	owner, name, ok := splitOwnerRepo(path)
	if !ok {
		return ports.SCMRepo{}, false
	}
	return ports.SCMRepo{Provider: domain.ForgejoProvider, Host: h.Authority, Owner: owner, Name: name, Repo: owner + "/" + name}, true
}

func splitRemote(remote string) (host, path string, ok bool) {
	if m := scpRemoteRe.FindStringSubmatch(remote); m != nil {
		return m[1], m[2], true
	}
	u, err := url.Parse(remote)
	if err != nil || u.Host == "" {
		return "", "", false
	}
	switch strings.ToLower(u.Scheme) {
	case "https", "http", "ssh", "git":
		return u.Host, u.Path, true
	}
	return "", "", false
}

func splitOwnerRepo(path string) (owner, name string, ok bool) {
	parts := strings.Split(strings.TrimSuffix(strings.Trim(path, "/"), ".git"), "/")
	if len(parts) != 2 {
		return "", "", false
	}
	for _, part := range parts {
		if part == "" || part == "." || part == ".." {
			return "", "", false
		}
	}
	return parts[0], parts[1], true
}

// AuthenticatedIdentityForHost returns the account behind host's token
// (GET /user). Results are cached per host for the provider's lifetime.
func (p *Provider) AuthenticatedIdentityForHost(ctx context.Context, host string) (ports.SCMIdentity, error) {
	h, ok := p.hostFor(host)
	if !ok {
		return ports.SCMIdentity{}, fmt.Errorf("%w: %q", ErrHostNotAllowed, host)
	}
	p.identityMu.Lock()
	defer p.identityMu.Unlock()
	if ident, ok := p.identities[h.Hostname]; ok {
		return ident, nil
	}
	c, err := p.clientFor(h.Hostname)
	if err != nil {
		return ports.SCMIdentity{}, err
	}
	resp, err := c.get(ctx, "/user", nil)
	if err != nil {
		return ports.SCMIdentity{}, err
	}
	var user struct {
		Login string `json:"login"`
	}
	if err := json.Unmarshal(resp.Body, &user); err != nil {
		return ports.SCMIdentity{}, fmt.Errorf("forgejo scm: decode authenticated user: %w", err)
	}
	login := strings.TrimSpace(user.Login)
	if login == "" {
		return ports.SCMIdentity{}, errors.New("forgejo scm: authenticated user has no login")
	}
	ident := ports.SCMIdentity{Login: login, Human: !isBotLogin(login)}
	p.identities[h.Hostname] = ident
	return ident, nil
}

// SCMCredentialsAvailable reports whether the default token or any
// per-host token is configured.
func (p *Provider) SCMCredentialsAvailable(ctx context.Context) (bool, error) {
	sources := make([]TokenSource, 0, 1+len(p.hostTokens))
	if p.token != nil {
		sources = append(sources, p.token)
	}
	for _, src := range p.hostTokens {
		sources = append(sources, src)
	}
	for _, src := range sources {
		_, err := src.Token(ctx)
		if err == nil {
			return true, nil
		}
		if !errors.Is(err, ErrNoToken) {
			return false, err
		}
	}
	return false, nil
}

// knownBotLogins are automation accounts without a bot suffix.
var knownBotLogins = map[string]bool{
	"renovate":        true,
	"forgejo-actions": true,
	"gitea-actions":   true,
	"ghost":           true,
	"dependabot":      true,
}

// isBotLogin reports whether login looks like an automation account.
func isBotLogin(login string) bool {
	l := strings.ToLower(strings.TrimSpace(login))
	return strings.HasSuffix(l, "[bot]") || strings.HasSuffix(l, "-bot") || knownBotLogins[l]
}
