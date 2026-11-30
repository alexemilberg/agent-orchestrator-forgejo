package forgejo

import (
	"context"
	"net/http"
	"testing"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

const commitFixture = `{"url": "BASE/api/v1/repos/old/app/git/commits/` + liveHead + `", "sha": "` + liveHead + `",
  "created": "2026-11-22T18:00:00Z",
  "commit": {"message": "add", "author": {"name": "a", "date": "2026-11-22T17:00:00Z"},
             "committer": {"name": "a", "date": "2026-11-22T18:00:00Z"}}}`

const noStatusFixture = `{"state": "", "sha": "` + liveHead + `", "total_count": 0, "statuses": []}`

const pendingStatusFixture = `{"state": "pending", "sha": "` + liveHead + `", "total_count": 1,
  "statuses": [{"id": 1, "status": "pending", "context": "ci / check (pull_request)"}]}`

func headChecksFixture(fake *fakeForgejo, status, runs string) {
	fake.json("/repos/old/app/commits/"+liveHead+"/status", status)
	fake.json("/repos/old/app/git/commits/"+liveHead, commitFixture)
	if runs != "" {
		fake.json("/repos/old/app/actions/runs", runs)
	}
}

func TestHeadChecks(t *testing.T) {
	since := time.Date(2026, 11, 22, 18, 0, 0, 0, time.UTC)
	for _, tc := range []struct {
		name   string
		status string
		runs   string // "" serves no runs API (404)
		want   ports.SCMHeadChecks
	}{
		{"nothing checks the head", noStatusFixture, `{"workflow_runs": [], "total_count": 0}`, ports.SCMHeadChecks{Since: since}},
		{"no runs API", noStatusFixture, "", ports.SCMHeadChecks{Since: since}},
		{"a run that has not posted a status", noStatusFixture, `{"workflow_runs": [{"id": 9}], "total_count": 1}`, ports.SCMHeadChecks{Suites: 1, Started: 1, Since: since}},
		{"pending status", pendingStatusFixture, `{"workflow_runs": [{"id": 9}], "total_count": 1}`, ports.SCMHeadChecks{Suites: 1, Started: 1, Statuses: 1, Since: since}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			p, fake, _, repo := newObserverFixture(t)
			headChecksFixture(fake, tc.status, tc.runs)
			var query string
			if tc.runs != "" {
				fake.handle("/repos/old/app/actions/runs", func(w http.ResponseWriter, r *http.Request) {
					query = r.URL.RawQuery
					writeFixture(w, r, tc.runs)
				})
			}
			got, err := p.HeadChecks(context.Background(), repo, liveHead)
			if err != nil {
				t.Fatalf("HeadChecks: %v", err)
			}
			if !got.Since.Equal(tc.want.Since) {
				t.Errorf("Since = %v, want %v", got.Since, tc.want.Since)
			}
			got.Since = tc.want.Since
			if got != tc.want {
				t.Errorf("HeadChecks = %+v, want %+v", got, tc.want)
			}
			if tc.runs != "" && query != "head_sha="+liveHead+"&limit=1" {
				t.Errorf("runs query = %q", query)
			}
		})
	}
}

func TestHeadChecksErrors(t *testing.T) {
	p, fake, _, repo := newObserverFixture(t)
	if _, err := p.HeadChecks(context.Background(), repo, "abc"); err == nil {
		t.Error("invalid sha accepted")
	}
	fake.handle("/repos/old/app/commits/"+liveHead+"/status", func(w http.ResponseWriter, _ *http.Request) {
		writeStatus(w, http.StatusInternalServerError, `{"message":"boom"}`)
	})
	if _, err := p.HeadChecks(context.Background(), repo, liveHead); err == nil {
		t.Error("a failed status read must fail HeadChecks, not read as no checks")
	}
	fake.json("/repos/old/app/commits/"+liveHead+"/status", noStatusFixture)
	fake.handle("/repos/old/app/actions/runs", func(w http.ResponseWriter, _ *http.Request) {
		writeStatus(w, http.StatusInternalServerError, `{"message":"boom"}`)
	})
	if _, err := p.HeadChecks(context.Background(), repo, liveHead); err == nil {
		t.Error("a failed runs read (other than 404) must fail HeadChecks")
	}
}
