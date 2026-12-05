package daemon

// forgejo: this file is fork-only. It registers the Forgejo/Gitea SCM
// provider and issue tracker. Their configuration (AO_FORGEJO_HOSTS,
// AO_FORGEJO_TOKEN, AO_FORGEJO_HOST_TOKENS) is read from the environment
// inside the adapter, so no config struct is threaded through the daemon.

import (
	"log/slog"

	scmforgejo "github.com/aoagents/agent-orchestrator/backend/internal/adapters/scm/forgejo"
	scmmulti "github.com/aoagents/agent-orchestrator/backend/internal/adapters/scm/multi"
	trackerforgejo "github.com/aoagents/agent-orchestrator/backend/internal/adapters/tracker/forgejo"
	trackermulti "github.com/aoagents/agent-orchestrator/backend/internal/adapters/tracker/multi"
	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/errors"
)

// withForgejoTracker appends the Forgejo issue tracker to named when a
// Forgejo token is configured, like withForgejoSCMProvider.
func withForgejoTracker(named []trackermulti.NamedTracker, logger *slog.Logger) []trackermulti.NamedTracker {
	p := newForgejoSCMProvider(logger)
	if p == nil {
		return named
	}
	return append(named, trackermulti.NamedTracker{Key: string(domain.TrackerProviderForgejo), Tracker: trackerforgejo.New(p)})
}

// withForgejoSCMProvider appends the Forgejo provider to named when a Forgejo
// token is configured. Without one, Forgejo repositories are simply not
// observed; that is the normal case for users without Forgejo, so it logs
// at debug level only.
func withForgejoSCMProvider(named []scmmulti.NamedProvider, logger *slog.Logger) []scmmulti.NamedProvider {
	p := newForgejoSCMProvider(logger)
	if p == nil {
		return named
	}
	return append(named, scmmulti.NamedProvider{Key: domain.ForgejoProvider, Provider: p})
}

// withForgejoSCMMerger appends the Forgejo provider to the PR merge
// providers when a Forgejo token is configured, like withForgejoSCMProvider.
func withForgejoSCMMerger(named []scmmulti.NamedMerger, logger *slog.Logger) []scmmulti.NamedMerger {
	p := newForgejoSCMProvider(logger)
	if p == nil {
		return named
	}
	return append(named, scmmulti.NamedMerger{Key: domain.ForgejoProvider, Merger: p})
}

// newForgejoSCMProvider builds the provider from the environment, or returns
// nil when no token is configured or setup fails.
func newForgejoSCMProvider(logger *slog.Logger) *scmforgejo.Provider {
	if logger == nil {
		logger = slog.Default()
	}
	p, err := scmforgejo.NewProviderFromEnv(logger)
	switch {
	case errors.Is(err, scmforgejo.ErrNoToken):
		logger.Debug("scm provider disabled: no Forgejo token", "provider", domain.ForgejoProvider)
		return nil
	case err != nil:
		logger.Warn("scm provider disabled: setup failed", "provider", domain.ForgejoProvider, "err", err)
		return nil
	}
	return p
}
