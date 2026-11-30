package forgejo

import (
	"context"
	"errors"
	"fmt"
	"os"
	"strings"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
)

// HostTokensEnv holds per-host token overrides, "host=token,host=token".
const HostTokensEnv = "AO_FORGEJO_HOST_TOKENS" //nolint:gosec // G101: an environment variable name, not a credential

// DefaultTokenEnvVars are read in order for the default token.
var DefaultTokenEnvVars = []string{"AO_FORGEJO_TOKEN", "FORGEJO_TOKEN", "GITEA_TOKEN"}

// ErrNoToken is returned when no token source yields a non-empty token.
var ErrNoToken = errors.New("forgejo scm: no token configured")

// ErrAuthFailed is returned when the server rejects the token (401/403).
var ErrAuthFailed = errors.New("forgejo scm: authentication failed")

// TokenSource yields an API token on demand.
type TokenSource interface {
	Token(ctx context.Context) (string, error)
}

// StaticTokenSource is a literal token.
type StaticTokenSource string

// Token returns the trimmed token, or ErrNoToken when it is empty.
func (s StaticTokenSource) Token(context.Context) (string, error) {
	if t := strings.TrimSpace(string(s)); t != "" {
		return t, nil
	}
	return "", ErrNoToken
}

// EnvTokenSource reads the first non-empty variable of EnvVars, or of
// DefaultTokenEnvVars when EnvVars is empty.
type EnvTokenSource struct {
	EnvVars []string
}

// Token returns the first non-empty configured variable's value.
func (s EnvTokenSource) Token(context.Context) (string, error) {
	vars := s.EnvVars
	if len(vars) == 0 {
		vars = DefaultTokenEnvVars
	}
	for _, name := range vars {
		if v := strings.TrimSpace(os.Getenv(name)); v != "" {
			return v, nil
		}
	}
	return "", ErrNoToken
}

// ParseHostTokens parses "host=token,host=token" into tokens keyed by
// hostname (a port or scheme in the host is ignored, matching how hosts are
// matched). Errors name the host or entry position, never the token.
func ParseHostTokens(raw string) (map[string]string, error) {
	tokens := map[string]string{}
	for i, entry := range strings.Split(raw, ",") {
		entry = strings.TrimSpace(entry)
		if entry == "" {
			continue
		}
		host, token, ok := strings.Cut(entry, "=")
		hostname := domain.ForgejoHostname(host)
		token = strings.TrimSpace(token)
		switch {
		case !ok || hostname == "":
			return nil, fmt.Errorf("invalid %s entry %d: expected host=token", HostTokensEnv, i+1)
		case token == "" || strings.ContainsRune(token, '='):
			return nil, fmt.Errorf("invalid %s entry for %q: malformed token", HostTokensEnv, hostname)
		}
		if _, dup := tokens[hostname]; dup {
			return nil, fmt.Errorf("invalid %s: %q is listed more than once", HostTokensEnv, hostname)
		}
		tokens[hostname] = token
	}
	return tokens, nil
}
