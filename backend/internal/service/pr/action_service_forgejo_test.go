package pr

// forgejo: fork-only tests for the marked line in mapResolveError.

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	scmforgejo "github.com/aoagents/agent-orchestrator/backend/internal/adapters/scm/forgejo"
	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

func TestMapResolveErrorReportsUnsupportedProviders(t *testing.T) {
	err := mapResolveError(&ports.SCMUnsupportedError{Reason: "no resolve API"})
	if !errors.Is(err, ErrUnsupported) {
		t.Fatalf("err = %v, want ErrUnsupported", err)
	}
	if got := ports.SCMUnsupportedReason(err); got != "no resolve API" {
		t.Errorf("reason = %q, want it kept", got)
	}
	if err := mapResolveError(fmt.Errorf("%w: plain", ports.ErrSCMUnsupported)); !errors.Is(err, ErrUnsupported) {
		t.Errorf("plain unsupported: err = %v, want ErrUnsupported", err)
	}
	if err := mapResolveError(errors.New("boom")); errors.Is(err, ErrUnsupported) || errors.Is(err, ErrPRNotFound) {
		t.Errorf("other errors: err = %v, want unmapped", err)
	}
}

// forgejoHeadChecksServer serves what Forgejo 14 reports for a head's checks:
// the combined status, Actions runs for the SHA, and the commit.
func forgejoHeadChecksServer(t *testing.T, sha string, statuses, runs int, committed time.Time) *httptest.Server {
	t.Helper()
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		switch r.URL.Path {
		case "/api/v1/repos/acme/widgets/commits/" + sha + "/status":
			list := make([]string, statuses)
			for i := range list {
				list[i] = `{"id": 1, "status": "pending", "context": "ci / test (pull_request)"}`
			}
			fmt.Fprintf(w, `{"state": "", "total_count": %d, "statuses": [%s]}`, statuses, strings.Join(list, ","))
		case "/api/v1/repos/acme/widgets/actions/runs":
			fmt.Fprintf(w, `{"total_count": %d, "workflow_runs": []}`, runs)
		case "/api/v1/repos/acme/widgets/git/commits/" + sha:
			fmt.Fprintf(w, `{"sha": %q, "commit": {"committer": {"date": %q}}}`, sha, committed.Format(time.RFC3339))
		default:
			http.NotFound(w, r)
		}
	}))
	t.Cleanup(srv.Close)
	return srv
}

// A Forgejo PR whose head nothing checks merges once the head is settled;
// a head with a run or a status, or with failing or pending CI, does not.
func TestActionServiceMerge_ForgejoNoChecks(t *testing.T) {
	for _, tc := range []struct {
		name     string
		ci       domain.CIState
		statuses int
		runs     int
		age      time.Duration
		merges   bool
	}{
		{name: "nothing checks the head", ci: domain.CIUnknown, age: 3 * time.Minute, merges: true},
		{name: "pushed seconds ago", ci: domain.CIUnknown, age: 10 * time.Second},
		{name: "an Actions run has not posted a status yet", ci: domain.CIUnknown, runs: 1, age: time.Hour},
		{name: "a status was posted", ci: domain.CIUnknown, statuses: 1, age: time.Hour},
		{name: "checks pending", ci: domain.CIPending, statuses: 1, runs: 1, age: time.Hour},
		{name: "checks failing", ci: domain.CIFailing, statuses: 1, runs: 1, age: time.Hour},
	} {
		t.Run(tc.name, func(t *testing.T) {
			pr, scm := mergeableActionFixture()
			srv := forgejoHeadChecksServer(t, pr.HeadSHA, tc.statuses, tc.runs, mergeNow.Add(-tc.age))
			hosts, rejected := domain.ParseForgejoHostEntries([]string{srv.URL})
			if len(rejected) > 0 {
				t.Fatal(rejected)
			}
			authority := strings.TrimPrefix(srv.URL, "http://")
			pr.Provider, pr.Host, pr.URL = domain.ForgejoProvider, authority, srv.URL+"/acme/widgets/pulls/42"
			scm.observation.PR.URL = pr.URL
			scm.observation.CI = ports.SCMCIObservation{Summary: string(tc.ci), HeadSHA: pr.HeadSHA}
			if tc.ci != domain.CIUnknown {
				scm.observation.CI.Checks = []ports.SCMCheckObservation{{Name: "ci / test (pull_request)", Status: string(tc.ci)}}
			}
			provider := scmforgejo.NewProvider(scmforgejo.ProviderOptions{Hosts: hosts, Token: scmforgejo.StaticTokenSource("t"), HTTPClient: srv.Client()})
			deps := ActionDeps{Store: &fakeActionStore{pr: pr, ok: true}, Reader: scm, Merger: scm, HeadChecks: provider, Clock: func() time.Time { return mergeNow }}

			_, err := NewActionService(deps).Merge(context.Background(), MergeRequest{PRID: "42", PRURL: pr.URL, ExpectedHeadSHA: pr.HeadSHA, AllowNoChecks: true})
			if tc.merges != (err == nil) || tc.merges != (scm.mergeCalls == 1) {
				t.Fatalf("err = %v, merge calls = %d, want merged = %v", err, scm.mergeCalls, tc.merges)
			}
			if !tc.merges && !errors.Is(err, ErrPRPreconditions) {
				t.Errorf("err = %v, want ErrPRPreconditions", err)
			}
		})
	}
}
