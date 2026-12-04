package forgejo

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"net/url"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

const (
	pageLimit                   = "50" // Forgejo's default MAX_RESPONSE_ITEMS
	fetchConcurrency            = 5
	maxBatchSize                = 25
	reviewCommentLimitPerThread = 5
	maxReviewCommentFetches     = 50
	// conflictDelay is how long mergeable=false must hold for one head SHA
	// before it is reported as a conflict: Forgejo also reports false while
	// its merge check runs.
	conflictDelay = 60 * time.Second
	// unmergeableMemoTTL drops conflict-delay records nobody refreshed.
	unmergeableMemoTTL = time.Hour
)

// ---------------------------------------------------------------------------
// Wire types (Forgejo API v1, Gitea-compatible)
// ---------------------------------------------------------------------------

type apiUser struct {
	Login     string `json:"login"`
	AvatarURL string `json:"avatar_url"`
}

type apiRepo struct {
	ID            int64  `json:"id"`
	FullName      string `json:"full_name"`
	DefaultBranch string `json:"default_branch"`
}

type apiBranch struct {
	Ref    string   `json:"ref"`
	SHA    string   `json:"sha"`
	RepoID int64    `json:"repo_id"`
	Repo   *apiRepo `json:"repo"`
}

type apiPullRequest struct {
	ID                 int64      `json:"id"`
	Number             int        `json:"number"`
	Title              string     `json:"title"`
	State              string     `json:"state"`
	Draft              bool       `json:"draft"`
	HTMLURL            string     `json:"html_url"`
	User               *apiUser   `json:"user"`
	Merged             bool       `json:"merged"`
	MergedAt           *time.Time `json:"merged_at"`
	MergeCommitSHA     *string    `json:"merge_commit_sha"`
	Mergeable          bool       `json:"mergeable"`
	MergeBase          string     `json:"merge_base"`
	Head               apiBranch  `json:"head"`
	Base               apiBranch  `json:"base"`
	RequestedReviewers []apiUser  `json:"requested_reviewers"`
	// RequestedTeams is requested_reviewers_teams; older instances omit it.
	RequestedTeams []apiTeam  `json:"requested_reviewers_teams"`
	Body           string     `json:"body"`
	Labels         []apiLabel `json:"labels"`
	Additions      *int       `json:"additions"`
	Deletions      *int       `json:"deletions"`
	ChangedFiles   *int       `json:"changed_files"`
	CreatedAt      *time.Time `json:"created_at"`
	UpdatedAt      *time.Time `json:"updated_at"`
	ClosedAt       *time.Time `json:"closed_at"`
}

type apiCommitStatus struct {
	ID          int64  `json:"id"`
	Status      string `json:"status"`
	State       string `json:"state"` // some versions name the field "state"
	TargetURL   string `json:"target_url"`
	Description string `json:"description"`
	Context     string `json:"context"`
}

func (s apiCommitStatus) status() string {
	return strings.ToLower(firstNonEmpty(s.Status, s.State))
}

type apiCombinedStatus struct {
	State      string            `json:"state"`
	TotalCount int               `json:"total_count"`
	Statuses   []apiCommitStatus `json:"statuses"`
}

type apiReview struct {
	ID            int64      `json:"id"`
	User          *apiUser   `json:"user"`
	State         string     `json:"state"`
	Body          string     `json:"body"`
	CommitID      string     `json:"commit_id"`
	Dismissed     bool       `json:"dismissed"`
	CommentsCount int        `json:"comments_count"`
	SubmittedAt   *time.Time `json:"submitted_at"`
	UpdatedAt     *time.Time `json:"updated_at"`
	HTMLURL       string     `json:"html_url"`
}

type apiReviewComment struct {
	ID               int64      `json:"id"`
	Body             string     `json:"body"`
	User             *apiUser   `json:"user"`
	Resolver         *apiUser   `json:"resolver"`
	ReviewID         int64      `json:"pull_request_review_id"`
	Path             string     `json:"path"`
	Position         int        `json:"position"`
	OriginalPosition int        `json:"original_position"`
	HTMLURL          string     `json:"html_url"`
	CreatedAt        *time.Time `json:"created_at"`
}

func userLogin(u *apiUser) string {
	if u == nil {
		return ""
	}
	return u.Login
}

func repoPath(repo ports.SCMRepo) string {
	return "/repos/" + url.PathEscape(repo.Owner) + "/" + url.PathEscape(repo.Name)
}

func prCacheKey(repo ports.SCMRepo, number int) string {
	return domain.ForgejoHostname(repo.Host) + "|" + strings.ToLower(repo.Repo) + "#" + strconv.Itoa(number)
}

func hashJSON(v any) string {
	b, _ := json.Marshal(v)
	h := sha256.Sum256(b)
	return hex.EncodeToString(h[:])
}

// ---------------------------------------------------------------------------
// Repository listing
// ---------------------------------------------------------------------------

// RepoPRListGuard hashes the most recently updated PR of any state. Forgejo
// sends no ETag on API JSON, so the body hash stands in for one; listing all
// states means a merge or close changes the hash too.
func (p *Provider) RepoPRListGuard(ctx context.Context, repo ports.SCMRepo, etag string) (ports.SCMGuardResult, error) {
	c, err := p.clientFor(repo.Host)
	if err != nil {
		return ports.SCMGuardResult{}, err
	}
	q := url.Values{"state": {"all"}, "sort": {"recentupdate"}, "limit": {"1"}}
	resp, err := c.get(ctx, repoPath(repo)+"/pulls", q)
	if err != nil {
		return ports.SCMGuardResult{}, err
	}
	h := sha256.Sum256(resp.Body)
	sum := hex.EncodeToString(h[:])
	return ports.SCMGuardResult{ETag: sum, NotModified: etag != "" && etag == sum}, nil
}

// ListPRsByRepo lists PRs of every state, most recently updated first. Forgejo
// has no updated-after filter, so paging stops at the first PR older than
// updatedAfter (zero lists up to the page cap). Listed PRs are cached for
// FetchPullRequests in the same cycle.
func (p *Provider) ListPRsByRepo(ctx context.Context, repo ports.SCMRepo, updatedAfter time.Time) ([]ports.SCMPRObservation, error) {
	c, err := p.clientFor(repo.Host)
	if err != nil {
		return nil, err
	}
	var out []ports.SCMPRObservation
	q := url.Values{"state": {"all"}, "sort": {"recentupdate"}, "limit": {pageLimit}}
	_, err = c.getPages(ctx, repoPath(repo)+"/pulls", q, func(body []byte) (bool, error) {
		var prs []apiPullRequest
		if err := json.Unmarshal(body, &prs); err != nil {
			return false, fmt.Errorf("forgejo scm: decode PR list: %w", err)
		}
		for i := range prs {
			if !updatedAfter.IsZero() && prs[i].UpdatedAt != nil && prs[i].UpdatedAt.Before(updatedAfter) {
				return false, nil
			}
			p.prCache.set(prCacheKey(repo, prs[i].Number), prs[i])
			out = append(out, prObservation(repo, &prs[i]))
		}
		return len(prs) > 0, nil
	})
	if err != nil {
		return nil, err
	}
	return out, nil
}

// ListOpenPRsByBranch lists open PRs whose head is branch in repo itself;
// PRs from forks are dropped, matching the other providers.
func (p *Provider) ListOpenPRsByBranch(ctx context.Context, repo ports.SCMRepo, branch string) ([]ports.SCMPRObservation, error) {
	c, err := p.clientFor(repo.Host)
	if err != nil {
		return nil, err
	}
	var out []ports.SCMPRObservation
	q := url.Values{"state": {"open"}, "sort": {"recentupdate"}, "limit": {pageLimit}}
	_, err = c.getPages(ctx, repoPath(repo)+"/pulls", q, func(body []byte) (bool, error) {
		var prs []apiPullRequest
		if err := json.Unmarshal(body, &prs); err != nil {
			return false, fmt.Errorf("forgejo scm: decode PR list: %w", err)
		}
		for i := range prs {
			if prs[i].Head.Ref != branch || headFromFork(&prs[i]) {
				continue
			}
			obs := prObservation(repo, &prs[i])
			obs.BaseRepo = repo.Repo
			out = append(out, obs)
		}
		return len(prs) > 0, nil
	})
	if err != nil {
		return nil, err
	}
	return out, nil
}

func headFromFork(pr *apiPullRequest) bool {
	return pr.Head.RepoID != 0 && pr.Base.RepoID != 0 && pr.Head.RepoID != pr.Base.RepoID
}

// wipPrefixes are Forgejo's default work-in-progress title prefixes, used
// when the server does not report "draft".
var wipPrefixes = []string{"wip:", "[wip]", "draft:", "[draft]"}

func isDraft(pr *apiPullRequest) bool {
	if pr.Draft {
		return true
	}
	title := strings.ToLower(strings.TrimSpace(pr.Title))
	for _, prefix := range wipPrefixes {
		if strings.HasPrefix(title, prefix) {
			return true
		}
	}
	return false
}

func normalizePRState(pr *apiPullRequest) domain.PRState {
	switch {
	case pr.Merged:
		return domain.PRStateMerged
	case pr.State == "open" && isDraft(pr):
		return domain.PRStateDraft
	case pr.State == "open":
		return domain.PRStateOpen
	default:
		return domain.PRStateClosed
	}
}

func prObservation(repo ports.SCMRepo, pr *apiPullRequest) ports.SCMPRObservation {
	fork := headFromFork(pr)
	headRepo := canonicalRepoFromPRURL(repo.Host, pr.HTMLURL, repo.Repo)
	if fork {
		headRepo = ""
		if pr.Head.Repo != nil {
			headRepo = pr.Head.Repo.FullName
		}
	}
	obs := ports.SCMPRObservation{
		ProviderID:        providerID(pr.ID),
		URL:               pr.HTMLURL,
		HTMLURL:           pr.HTMLURL,
		Number:            pr.Number,
		State:             string(normalizePRState(pr)),
		Draft:             isDraft(pr),
		Merged:            pr.Merged,
		Closed:            !pr.Merged && pr.State != "open",
		SourceBranch:      pr.Head.Ref,
		HeadRepo:          headRepo,
		HeadFromFork:      fork,
		TargetBranch:      pr.Base.Ref,
		HeadSHA:           pr.Head.SHA,
		Title:             pr.Title,
		Author:            userLogin(pr.User),
		BaseSHA:           firstNonEmpty(pr.MergeBase, pr.Base.SHA),
		ProviderState:     pr.State,
		ProviderMergeable: strconv.FormatBool(pr.Mergeable),
		CreatedAtProvider: safeTime(pr.CreatedAt),
		UpdatedAtProvider: safeTime(pr.UpdatedAt),
		MergedAtProvider:  safeTime(pr.MergedAt),
		ClosedAtProvider:  safeTime(pr.ClosedAt),
	}
	if pr.User != nil {
		obs.AuthorAvatarURL = pr.User.AvatarURL
	}
	if pr.Base.Repo != nil {
		obs.BaseRepo = pr.Base.Repo.FullName
		obs.HeadIsDefaultBranch = !fork && pr.Base.Repo.DefaultBranch != "" && pr.Head.Ref == pr.Base.Repo.DefaultBranch
	}
	if pr.MergeCommitSHA != nil {
		obs.MergeCommitSHA = *pr.MergeCommitSHA
	}
	if pr.Additions != nil {
		obs.Additions = *pr.Additions
	}
	if pr.Deletions != nil {
		obs.Deletions = *pr.Deletions
	}
	if pr.ChangedFiles != nil {
		obs.ChangedFiles = *pr.ChangedFiles
	}
	return obs
}

func providerID(id int64) string {
	if id <= 0 {
		return ""
	}
	return strconv.FormatInt(id, 10)
}

func safeTime(t *time.Time) time.Time {
	if t == nil {
		return time.Time{}
	}
	return *t
}

// canonicalRepoFromPRURL reads owner/repo from a PR web URL on host, which
// carries the repository's current name after a rename.
func canonicalRepoFromPRURL(host, rawURL, fallback string) string {
	u, err := url.Parse(strings.TrimSpace(rawURL))
	if err != nil || domain.ForgejoHostname(u.Host) != domain.ForgejoHostname(host) {
		return fallback
	}
	parts := strings.Split(strings.Trim(u.Path, "/"), "/")
	if len(parts) == 4 && parts[2] == "pulls" && parts[0] != "" && parts[1] != "" {
		return parts[0] + "/" + parts[1]
	}
	return fallback
}

// ---------------------------------------------------------------------------
// CI
// ---------------------------------------------------------------------------

// CommitChecksGuard hashes the commit's combined status (state and each
// status), leaving out the repository object Forgejo embeds, which changes on
// every push to any branch. The hash also changes once a PR at headSHA has
// held mergeable=false for conflictDelay, so the observer re-fetches it on
// the next poll to confirm the conflict instead of at its next scheduled
// refresh.
func (p *Provider) CommitChecksGuard(ctx context.Context, repo ports.SCMRepo, headSHA, etag string) (ports.SCMGuardResult, error) {
	if headSHA == "" {
		return ports.SCMGuardResult{}, fmt.Errorf("forgejo scm: empty head SHA: %w", ErrNotFound)
	}
	c, err := p.clientFor(repo.Host)
	if err != nil {
		return ports.SCMGuardResult{}, err
	}
	resp, err := c.get(ctx, repoPath(repo)+"/commits/"+url.PathEscape(headSHA)+"/status", url.Values{"limit": {pageLimit}})
	if err != nil {
		return ports.SCMGuardResult{}, err
	}
	var combined apiCombinedStatus
	if err := json.Unmarshal(resp.Body, &combined); err != nil {
		return ports.SCMGuardResult{}, fmt.Errorf("forgejo scm: decode commit status: %w", err)
	}
	sum := hashJSON(struct {
		Status      apiCombinedStatus
		ConflictDue bool
	}{combined, p.conflictDue(repo.Host, headSHA, p.now())})
	return ports.SCMGuardResult{ETag: sum, NotModified: etag != "" && etag == sum}, nil
}

func (p *Provider) fetchCI(ctx context.Context, c *Client, repo ports.SCMRepo, headSHA string) (ports.SCMCIObservation, error) {
	if headSHA == "" {
		return ports.SCMCIObservation{Summary: string(domain.CIUnknown)}, nil
	}
	var state string
	var statuses []apiCommitStatus
	first := true
	truncated, err := c.getPages(ctx, repoPath(repo)+"/commits/"+url.PathEscape(headSHA)+"/status", url.Values{"limit": {pageLimit}}, func(body []byte) (bool, error) {
		var combined apiCombinedStatus
		if err := json.Unmarshal(body, &combined); err != nil {
			return false, fmt.Errorf("forgejo scm: decode commit status: %w", err)
		}
		if first {
			state, first = combined.State, false
		}
		statuses = append(statuses, combined.Statuses...)
		return len(combined.Statuses) > 0, nil
	})
	if err != nil {
		return ports.SCMCIObservation{}, err
	}
	if len(statuses) == 0 {
		return ports.SCMCIObservation{Summary: string(domain.CIUnknown), HeadSHA: headSHA}, nil
	}
	var checks, failed []ports.SCMCheckObservation
	for _, s := range statuses {
		// Forgejo Actions reports target_url relative to the web root.
		s.TargetURL = c.webURL(s.TargetURL)
		check := ports.SCMCheckObservation{
			Name:       s.Context,
			Status:     string(statusToCheck(s.status())),
			Conclusion: s.status(),
			URL:        s.TargetURL,
			ProviderID: providerID(s.ID),
		}
		if check.Status == string(domain.PRCheckFailed) {
			// Forgejo has no log API for statuses: hand the agent the
			// description and a link instead, which also stops the observer
			// from calling FetchFailedCheckLogTail.
			check.LogTail = failureLogTail(s)
			failed = append(failed, check)
		}
		checks = append(checks, check)
	}
	return ports.SCMCIObservation{
		Summary:           string(combinedStateToCI(state)),
		HeadSHA:           headSHA,
		FailedFingerprint: failedFingerprint(headSHA, failed),
		Checks:            checks,
		FailedChecks:      failed,
		Partial:           truncated,
	}, nil
}

func combinedStateToCI(state string) domain.CIState {
	switch strings.ToLower(state) {
	case "success", "warning", "skipped":
		return domain.CIPassing
	case "failure", "error":
		return domain.CIFailing
	case "pending":
		return domain.CIPending
	default:
		return domain.CIUnknown
	}
}

func statusToCheck(status string) domain.PRCheckStatus {
	switch status {
	case "success", "warning":
		return domain.PRCheckPassed
	case "failure", "error":
		return domain.PRCheckFailed
	case "pending":
		return domain.PRCheckQueued
	case "skipped":
		return domain.PRCheckSkipped
	default:
		return domain.PRCheckUnknown
	}
}

func failureLogTail(s apiCommitStatus) string {
	parts := []string{fmt.Sprintf("%s: %s", firstNonEmpty(s.Context, "status"), s.status())}
	if d := strings.TrimSpace(s.Description); d != "" {
		parts = append(parts, d)
	}
	if s.TargetURL != "" {
		parts = append(parts, "Details: "+s.TargetURL)
	}
	return strings.Join(parts, "\n")
}

func failedFingerprint(headSHA string, checks []ports.SCMCheckObservation) string {
	if len(checks) == 0 {
		return ""
	}
	parts := make([]string, len(checks))
	for i, c := range checks {
		parts[i] = headSHA + "\x00" + c.Name + "\x00" + c.Status + "\x00" + c.Conclusion + "\x00" + c.URL + "\x00" + c.ProviderID
	}
	sort.Strings(parts)
	h := sha256.Sum256([]byte(strings.Join(parts, "\x1e")))
	return hex.EncodeToString(h[:])
}

// FetchFailedCheckLogTail is unsupported: Forgejo exposes no log API for
// commit statuses. Failed checks already carry a LogTail, so the observer
// does not call this.
func (p *Provider) FetchFailedCheckLogTail(context.Context, ports.SCMRepo, ports.SCMCheckObservation) (string, error) {
	return "", fmt.Errorf("%w: forgejo has no commit status log API", ports.ErrSCMUnsupported)
}

// ---------------------------------------------------------------------------
// Pull request details
// ---------------------------------------------------------------------------

// FetchPullRequests returns observations aligned with refs: result[i]
// answers refs[i], with a Fetched=false placeholder carrying the error when
// refs[i] could not be fetched. The first error is also returned.
func (p *Provider) FetchPullRequests(ctx context.Context, refs []ports.SCMPRRef) ([]ports.SCMObservation, error) {
	if len(refs) > maxBatchSize {
		return nil, fmt.Errorf("forgejo scm: batch size %d exceeds limit %d", len(refs), maxBatchSize)
	}
	results := make([]ports.SCMObservation, len(refs))
	var mu sync.Mutex
	var wg sync.WaitGroup
	sem := make(chan struct{}, fetchConcurrency)
	var firstErr error
	for i, ref := range refs {
		wg.Add(1)
		go func(idx int, r ports.SCMPRRef) {
			defer wg.Done()
			sem <- struct{}{}
			defer func() { <-sem }()
			obs, err := p.fetchPullRequest(ctx, r)
			mu.Lock()
			defer mu.Unlock()
			if err != nil {
				p.logger.Warn("forgejo scm: fetch PR failed", "repo", r.Repo.Repo, "pr", r.Number, "err", err)
				if firstErr == nil {
					firstErr = err
				}
				results[idx] = ports.SCMObservation{
					Fetched:  false,
					Provider: domain.ForgejoProvider,
					Host:     r.Repo.Host,
					Repo:     r.Repo.Repo,
					PR:       ports.SCMPRObservation{Number: r.Number, URL: r.URL},
					Error:    err,
				}
				return
			}
			results[idx] = obs
		}(i, ref)
	}
	wg.Wait()
	return results, firstErr
}

func (p *Provider) fetchPullRequest(ctx context.Context, ref ports.SCMPRRef) (ports.SCMObservation, error) {
	repo := ref.Repo
	c, err := p.clientFor(repo.Host)
	if err != nil {
		return ports.SCMObservation{}, err
	}
	pr, err := p.pullRequest(ctx, c, repo, ref.Number)
	if err != nil {
		return ports.SCMObservation{}, err
	}
	prObs := prObservation(repo, &pr)
	canonical := canonicalRepoFromPRURL(repo.Host, pr.HTMLURL, repo.Repo)
	if requested := strings.TrimSpace(ref.URL); requested != "" && requested != strings.TrimSpace(prObs.URL) {
		prObs.URLAlias = requested
	}
	// A transient failure in any sub-fetch fails the whole observation, so
	// the observer keeps the last durable CI/review state.
	ci, err := p.fetchCI(ctx, c, repo, pr.Head.SHA)
	if err != nil {
		return ports.SCMObservation{}, fmt.Errorf("forgejo scm: fetch CI: %w", err)
	}
	reviews, err := p.fetchReviews(ctx, c, repo, ref.Number, false)
	if err != nil {
		return ports.SCMObservation{}, fmt.Errorf("forgejo scm: fetch reviews: %w", err)
	}
	decision := reviewDecision(reviews, pr.RequestedReviewers)
	// Details are read when none are stored or the PR's updated_at moved from
	// the stored ones' (editing the body, labels or reviewers, pushing and
	// commenting all move it). They are view-only: a failed read keeps the
	// stored ones and marks them owed, so the next poll reads them again.
	if ref.DetailsUpdatedAt.IsZero() || !prObs.UpdatedAtProvider.Equal(ref.DetailsUpdatedAt) {
		details, err := p.fetchDetails(ctx, c, repo, &pr)
		if err != nil {
			p.logger.Warn("forgejo scm: PR details read failed; keeping the stored details", "repo", repo.Repo, "pr", ref.Number, "err", err)
			prObs.DetailsPending = true
		} else {
			prObs.Details = details
		}
	}
	now := p.now()
	return ports.SCMObservation{
		Fetched:      true,
		ObservedAt:   now,
		Provider:     domain.ForgejoProvider,
		Host:         repo.Host,
		Repo:         canonical,
		PR:           prObs,
		CI:           ci,
		Review:       ports.SCMReviewObservation{Decision: string(decision)},
		Mergeability: p.mergeability(repo, &pr, ci.Summary, decision, now),
	}, nil
}

// pullRequest returns the PR from this cycle's listing when fresh, else
// fetches it.
func (p *Provider) pullRequest(ctx context.Context, c *Client, repo ports.SCMRepo, number int) (apiPullRequest, error) {
	if pr, ok := p.prCache.get(prCacheKey(repo, number)); ok {
		return pr, nil
	}
	resp, err := c.get(ctx, repoPath(repo)+"/pulls/"+strconv.Itoa(number), nil)
	if err != nil {
		return apiPullRequest{}, err
	}
	var pr apiPullRequest
	if err := json.Unmarshal(resp.Body, &pr); err != nil {
		return apiPullRequest{}, fmt.Errorf("forgejo scm: decode PR: %w", err)
	}
	return pr, nil
}

// mergeability maps a PR to AO's merge readiness. Forgejo's mergeable flag is
// also false while its merge check runs, so a false value becomes a conflict
// only after it has held for conflictDelay on the same head SHA.
func (p *Provider) mergeability(repo ports.SCMRepo, pr *apiPullRequest, ciSummary string, decision domain.ReviewDecision, now time.Time) ports.SCMMergeabilityObservation {
	if pr.Merged || pr.State != "open" {
		return ports.SCMMergeabilityObservation{State: string(domain.MergeUnknown)}
	}
	if isDraft(pr) {
		return ports.SCMMergeabilityObservation{State: string(domain.MergeBlocked), Blockers: []string{"draft"}}
	}
	key := domain.ForgejoHostname(repo.Host) + "|" + providerID(pr.ID) + "|" + strconv.Itoa(pr.Number) + "|" + pr.Head.SHA
	if !pr.Mergeable {
		if now.Sub(p.firstUnmergeable(key, now)) < conflictDelay {
			return ports.SCMMergeabilityObservation{State: string(domain.MergeUnknown)}
		}
		return ports.SCMMergeabilityObservation{State: string(domain.MergeConflicting), Conflict: true, Blockers: []string{"conflicts"}}
	}
	p.clearUnmergeable(key)
	var blockers []string
	if ciSummary == string(domain.CIFailing) {
		blockers = append(blockers, "ci_failing")
	}
	switch decision {
	case domain.ReviewChangesRequest:
		blockers = append(blockers, "changes_requested")
	case domain.ReviewRequired:
		blockers = append(blockers, "review_required")
	}
	if len(blockers) > 0 {
		return ports.SCMMergeabilityObservation{State: string(domain.MergeBlocked), Blockers: blockers}
	}
	return ports.SCMMergeabilityObservation{State: string(domain.MergeMergeable), Mergeable: true}
}

func (p *Provider) firstUnmergeable(key string, now time.Time) time.Time {
	p.unmergeableMu.Lock()
	defer p.unmergeableMu.Unlock()
	if since, ok := p.unmergeableSince[key]; ok {
		return since
	}
	for k, since := range p.unmergeableSince {
		if now.Sub(since) > unmergeableMemoTTL {
			delete(p.unmergeableSince, k)
		}
	}
	p.unmergeableSince[key] = now
	return now
}

// conflictDue reports whether a PR whose head is headSHA on host has held
// mergeable=false for at least conflictDelay.
func (p *Provider) conflictDue(host, headSHA string, now time.Time) bool {
	prefix, suffix := domain.ForgejoHostname(host)+"|", "|"+headSHA
	p.unmergeableMu.Lock()
	defer p.unmergeableMu.Unlock()
	for key, since := range p.unmergeableSince {
		if strings.HasPrefix(key, prefix) && strings.HasSuffix(key, suffix) && now.Sub(since) >= conflictDelay {
			return true
		}
	}
	return false
}

func (p *Provider) clearUnmergeable(key string) {
	p.unmergeableMu.Lock()
	defer p.unmergeableMu.Unlock()
	delete(p.unmergeableSince, key)
}

// ---------------------------------------------------------------------------
// Reviews
// ---------------------------------------------------------------------------

// fetchReviews lists a PR's reviews. FetchPullRequests stores them for
// FetchReviewThreads in the same cycle (useCache).
func (p *Provider) fetchReviews(ctx context.Context, c *Client, repo ports.SCMRepo, number int, useCache bool) ([]apiReview, error) {
	key := prCacheKey(repo, number)
	if useCache {
		if reviews, ok := p.reviewCache.get(key); ok {
			return reviews, nil
		}
	}
	var reviews []apiReview
	_, err := c.getPages(ctx, repoPath(repo)+"/pulls/"+strconv.Itoa(number)+"/reviews", url.Values{"limit": {pageLimit}}, func(body []byte) (bool, error) {
		var page []apiReview
		if err := json.Unmarshal(body, &page); err != nil {
			return false, fmt.Errorf("forgejo scm: decode reviews: %w", err)
		}
		reviews = append(reviews, page...)
		return len(page) > 0, nil
	})
	if err != nil {
		return nil, err
	}
	p.reviewCache.set(key, reviews)
	return reviews, nil
}

// reviewDecision uses each reviewer's latest standing review: a dismissed
// review or a new review request clears it, and a plain comment does not
// change it. Any changes requested wins, then any approval, then pending
// review requests.
func reviewDecision(reviews []apiReview, requested []apiUser) domain.ReviewDecision {
	ordered := append([]apiReview(nil), reviews...)
	sort.SliceStable(ordered, func(i, j int) bool { return ordered[i].ID < ordered[j].ID })
	standing := map[string]string{}
	for _, r := range ordered {
		who := strings.ToLower(userLogin(r.User))
		if who == "" {
			continue
		}
		switch state := strings.ToUpper(r.State); {
		case r.Dismissed || state == "REQUEST_REVIEW":
			delete(standing, who)
		case state == "APPROVED" || state == "REQUEST_CHANGES":
			standing[who] = state
		}
	}
	approved := false
	for _, state := range standing {
		if state == "REQUEST_CHANGES" {
			return domain.ReviewChangesRequest
		}
		approved = true
	}
	switch {
	case approved:
		return domain.ReviewApproved
	case len(requested) > 0:
		return domain.ReviewRequired
	default:
		return domain.ReviewNone
	}
}

func reviewState(state string) domain.ReviewDecision {
	switch strings.ToUpper(state) {
	case "APPROVED":
		return domain.ReviewApproved
	case "REQUEST_CHANGES":
		return domain.ReviewChangesRequest
	default:
		return domain.ReviewNone
	}
}

// FetchReviewThreads returns the PR's review decision, submitted reviews, and
// inline review conversations. Forgejo returns review comments per review;
// they are grouped into threads by file and line, and a thread is resolved
// when any of its comments carries a resolver.
func (p *Provider) FetchReviewThreads(ctx context.Context, ref ports.SCMPRRef) (ports.SCMReviewObservation, error) {
	repo := ref.Repo
	c, err := p.clientFor(repo.Host)
	if err != nil {
		return ports.SCMReviewObservation{}, err
	}
	pr, err := p.pullRequest(ctx, c, repo, ref.Number)
	if err != nil {
		return ports.SCMReviewObservation{}, err
	}
	reviews, err := p.fetchReviews(ctx, c, repo, ref.Number, true)
	if err != nil {
		return ports.SCMReviewObservation{}, err
	}
	key, fingerprint := prCacheKey(repo, ref.Number), threadsFingerprint(&pr, reviews)
	if memo, ok := p.threadMemo.get(key); ok && memo.reusable(fingerprint) {
		return cloneReviewObservation(memo.obs), nil
	}

	var summaries []ports.SCMReviewSummaryObservation
	var comments []apiReviewComment
	fetches, partial := 0, false
	for _, r := range reviews {
		state := strings.ToUpper(r.State)
		if r.User == nil || r.Dismissed || state == "PENDING" || state == "REQUEST_REVIEW" {
			continue // drafts and review requests are not submitted reviews
		}
		summaries = append(summaries, ports.SCMReviewSummaryObservation{
			ID:          "review:" + providerID(r.ID),
			Author:      r.User.Login,
			State:       string(reviewState(state)),
			URL:         r.HTMLURL,
			Body:        r.Body,
			TargetSHA:   r.CommitID,
			IsBot:       isBotLogin(r.User.Login),
			SubmittedAt: safeTime(r.SubmittedAt),
		})
		if r.CommentsCount == 0 {
			continue
		}
		if fetches == maxReviewCommentFetches {
			partial = true
			continue
		}
		fetches++
		resp, err := c.get(ctx, repoPath(repo)+"/pulls/"+strconv.Itoa(ref.Number)+"/reviews/"+strconv.FormatInt(r.ID, 10)+"/comments", nil)
		if err != nil {
			return ports.SCMReviewObservation{}, fmt.Errorf("forgejo scm: fetch review %d comments: %w", r.ID, err)
		}
		var page []apiReviewComment
		if err := json.Unmarshal(resp.Body, &page); err != nil {
			return ports.SCMReviewObservation{}, fmt.Errorf("forgejo scm: decode review comments: %w", err)
		}
		comments = append(comments, page...)
	}

	obs := ports.SCMReviewObservation{
		Decision: string(reviewDecision(reviews, pr.RequestedReviewers)),
		Reviews:  summaries,
		Threads:  reviewThreads(comments),
		Partial:  partial,
	}
	p.threadMemo.set(key, threadMemoEntry{fingerprint: fingerprint, obs: cloneReviewObservation(obs)})
	return obs, nil
}

// reviewThreads groups inline comments into conversations by file and line,
// oldest comment first; the thread ID is its first comment's ID.
func reviewThreads(comments []apiReviewComment) []ports.SCMReviewThreadObservation {
	sort.SliceStable(comments, func(i, j int) bool { return comments[i].ID < comments[j].ID })
	var order []string
	groups := map[string][]apiReviewComment{}
	for _, cm := range comments {
		if cm.Path == "" {
			continue
		}
		key := cm.Path + "\x00" + strconv.Itoa(cm.Position) + "\x00" + strconv.Itoa(cm.OriginalPosition)
		if _, ok := groups[key]; !ok {
			order = append(order, key)
		}
		groups[key] = append(groups[key], cm)
	}
	threads := make([]ports.SCMReviewThreadObservation, 0, len(order))
	for _, key := range order {
		group := groups[key]
		root := group[0]
		thread := ports.SCMReviewThreadObservation{ID: providerID(root.ID), Path: root.Path, Line: root.Position, IsBot: true}
		if root.Position == 0 && root.OriginalPosition > 0 {
			// Forgejo sets only original_position on a comment on a deleted
			// line: the line counts in the old file.
			thread.Line, thread.Side = root.OriginalPosition, "LEFT"
		}
		for i, cm := range group {
			author := userLogin(cm.User)
			bot := isBotLogin(author)
			if !bot {
				thread.IsBot = false
			}
			if cm.Resolver != nil {
				thread.Resolved = true
			}
			if i < reviewCommentLimitPerThread {
				thread.Comments = append(thread.Comments, ports.SCMReviewCommentObservation{
					ID:        providerID(cm.ID),
					ReviewID:  providerID(cm.ReviewID),
					Author:    author,
					Body:      cm.Body,
					URL:       cm.HTMLURL,
					IsBot:     bot,
					CreatedAt: safeTime(cm.CreatedAt),
				})
			}
		}
		threads = append(threads, thread)
	}
	return threads
}
