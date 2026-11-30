package forgejo

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/url"
	"strings"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

var _ ports.SCMHeadChecksReader = (*Provider)(nil)

// HeadChecks reads what Forgejo knows about the checks on sha, so AO can tell
// a head nothing checks from one whose checks have not reported yet; AO's
// merge allows the first (when asked to) and never the second.
//
//   - Statuses is the commit's combined status total_count. Forgejo Actions
//     posts a pending status per job as soon as a run is created.
//   - Suites and Started count the Actions runs for sha. A run that has not
//     posted a status yet still means checks are coming.
//   - Since is the head commit's committer date: Forgejo records no push
//     time, and AO waits a settle period from it before an empty rollup
//     counts as "no checks".
//
// An instance without the Actions runs API (older Forgejo or Gitea) counts
// no runs; the commit statuses still guard the merge.
func (p *Provider) HeadChecks(ctx context.Context, repo ports.SCMRepo, sha string) (ports.SCMHeadChecks, error) {
	sha = strings.TrimSpace(sha)
	if !headSHAPattern.MatchString(sha) {
		return ports.SCMHeadChecks{}, errors.New("forgejo scm: invalid head sha")
	}
	c, err := p.clientFor(repo.Host)
	if err != nil {
		return ports.SCMHeadChecks{}, err
	}
	var out ports.SCMHeadChecks

	resp, err := c.get(ctx, repoPath(repo)+"/commits/"+url.PathEscape(sha)+"/status", nil)
	if err != nil {
		return ports.SCMHeadChecks{}, fmt.Errorf("forgejo scm: read commit statuses: %w", err)
	}
	var combined apiCombinedStatus
	if err := json.Unmarshal(resp.Body, &combined); err != nil {
		return ports.SCMHeadChecks{}, fmt.Errorf("forgejo scm: decode commit statuses: %w", err)
	}
	out.Statuses = max(combined.TotalCount, len(combined.Statuses))

	runs, err := actionRunsForSHA(ctx, c, repo, sha)
	if err != nil {
		return ports.SCMHeadChecks{}, err
	}
	out.Suites, out.Started = runs, runs

	resp, err = c.get(ctx, repoPath(repo)+"/git/commits/"+url.PathEscape(sha), url.Values{"stat": {"false"}, "verification": {"false"}, "files": {"false"}})
	if err != nil {
		return ports.SCMHeadChecks{}, fmt.Errorf("forgejo scm: read commit: %w", err)
	}
	var commit struct {
		Created *time.Time `json:"created"`
		Commit  struct {
			Committer struct {
				Date *time.Time `json:"date"`
			} `json:"committer"`
		} `json:"commit"`
	}
	if err := json.Unmarshal(resp.Body, &commit); err != nil {
		return ports.SCMHeadChecks{}, fmt.Errorf("forgejo scm: decode commit: %w", err)
	}
	out.Since = safeTime(commit.Commit.Committer.Date)
	if out.Since.IsZero() {
		out.Since = safeTime(commit.Created)
	}
	return out, nil
}

// actionRunsForSHA counts the repository's Forgejo Actions runs for sha. A
// 404 means the instance has no runs API (or Actions is off for the
// repository): no runs.
func actionRunsForSHA(ctx context.Context, c *Client, repo ports.SCMRepo, sha string) (int, error) {
	resp, err := c.get(ctx, repoPath(repo)+"/actions/runs", url.Values{"head_sha": {sha}, "limit": {"1"}})
	if errors.Is(err, ErrNotFound) {
		return 0, nil
	}
	if err != nil {
		return 0, fmt.Errorf("forgejo scm: read action runs: %w", err)
	}
	var runs struct {
		TotalCount int               `json:"total_count"`
		Runs       []json.RawMessage `json:"workflow_runs"`
	}
	if err := json.Unmarshal(resp.Body, &runs); err != nil {
		return 0, fmt.Errorf("forgejo scm: decode action runs: %w", err)
	}
	return max(runs.TotalCount, len(runs.Runs)), nil
}
