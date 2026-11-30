package forgejo

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/url"
	"strconv"
	"strings"

	scmforgejo "github.com/aoagents/agent-orchestrator/backend/internal/adapters/scm/forgejo"
	"github.com/aoagents/agent-orchestrator/backend/internal/adapters/tracker/httpkit"
	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

// pageLimit is Forgejo's default MAX_RESPONSE_ITEMS; the server caps larger
// values anyway.
const pageLimit = "50"

var (
	// ErrWrongProvider is returned for an id or repo of another provider.
	ErrWrongProvider = errors.New("forgejo tracker: not a forgejo tracker id")
	// ErrBadID is returned for a malformed native id or repo.
	ErrBadID = errors.New("forgejo tracker: malformed native id")
	// ErrTooManyIssues is returned when a listing has more pages than the
	// client follows and no Limit stopped it earlier.
	ErrTooManyIssues = errors.New("forgejo tracker: too many issues to list; narrow the filter")
)

// Source is the API access the tracker needs: the Forgejo SCM provider.
type Source interface {
	ClientFor(host string) (*scmforgejo.Client, error)
	Hosts() []domain.ForgejoHost
}

// Tracker implements ports.Tracker for Forgejo and Gitea instances.
type Tracker struct {
	src       Source
	preflight httpkit.PreflightCache
}

var _ ports.Tracker = (*Tracker)(nil)

// New returns a tracker reading issues through src.
func New(src Source) *Tracker {
	return &Tracker{src: src}
}

// NewFromEnv builds the tracker on a Forgejo provider configured from the
// environment (AO_FORGEJO_HOSTS, AO_FORGEJO_TOKEN, AO_FORGEJO_HOST_TOKENS).
// It returns scmforgejo.ErrNoToken when no token is configured.
func NewFromEnv(logger *slog.Logger) (*Tracker, error) {
	p, err := scmforgejo.NewProviderFromEnv(logger)
	if err != nil {
		return nil, err
	}
	return New(p), nil
}

// apiIssue is the subset of a Forgejo issue the tracker reads.
type apiIssue struct {
	Number  int    `json:"number"`
	Title   string `json:"title"`
	Body    string `json:"body"`
	State   string `json:"state"`
	HTMLURL string `json:"html_url"`
	Labels  []struct {
		Name string `json:"name"`
	} `json:"labels"`
	Assignees []struct {
		Login string `json:"login"`
	} `json:"assignees"`
	// PullRequest is set when the row is a pull request.
	PullRequest *json.RawMessage `json:"pull_request"`
}

// Get reads one issue. Forgejo issues and pull requests share a number
// space; like the GitHub tracker, Get returns whichever the number names.
func (t *Tracker) Get(ctx context.Context, id domain.TrackerID) (domain.Issue, error) {
	if id.Provider != domain.TrackerProviderForgejo {
		return domain.Issue{}, fmt.Errorf("%w: provider=%q", ErrWrongProvider, id.Provider)
	}
	owner, repo, number, err := parseNative(id.Native)
	if err != nil {
		return domain.Issue{}, err
	}
	c, err := t.src.ClientFor(id.Host)
	if err != nil {
		return domain.Issue{}, fmt.Errorf("forgejo tracker: %w", err)
	}
	var raw apiIssue
	if err := c.GetJSON(ctx, repoPath(owner, repo)+"/issues/"+strconv.Itoa(number), nil, &raw); err != nil {
		return domain.Issue{}, fmt.Errorf("forgejo tracker: get %s: %w", id.Native, err)
	}
	return issueFrom(c, owner+"/"+repo, id.Host, raw), nil
}

// List reads a repository's issues (never pull requests), newest first,
// following pages until filter.Limit is reached or no page is left.
func (t *Tracker) List(ctx context.Context, repo domain.TrackerRepo, filter domain.ListFilter) ([]domain.Issue, error) {
	if repo.Provider != domain.TrackerProviderForgejo {
		return nil, fmt.Errorf("%w: provider=%q", ErrWrongProvider, repo.Provider)
	}
	owner, name, err := parseRepo(repo.Native)
	if err != nil {
		return nil, err
	}
	c, err := t.src.ClientFor(repo.Host)
	if err != nil {
		return nil, fmt.Errorf("forgejo tracker: %w", err)
	}
	q := url.Values{"type": {"issues"}, "limit": {pageLimit}}
	switch filter.State {
	case domain.ListOpen:
		q.Set("state", "open")
	case domain.ListClosed:
		q.Set("state", "closed")
	default:
		q.Set("state", "all")
	}
	if len(filter.Labels) > 0 {
		q.Set("labels", strings.Join(filter.Labels, ","))
	}
	// "*" (anyone) and "none" are intake rules, not usernames: the caller
	// filters on them, so only a specific assignee narrows the request.
	if a := strings.TrimSpace(filter.Assignee); a != "" && a != "*" && !strings.EqualFold(a, "none") {
		q.Set("assigned_by", a)
	}

	out := make([]domain.Issue, 0)
	done := false
	truncated, err := c.GetPages(ctx, repoPath(owner, name)+"/issues", q, func(body []byte) (bool, error) {
		var page []apiIssue
		if err := json.Unmarshal(body, &page); err != nil {
			return false, fmt.Errorf("forgejo tracker: decode issues: %w", err)
		}
		issues := make([]domain.Issue, 0, len(page))
		for _, raw := range page {
			if raw.PullRequest != nil && string(*raw.PullRequest) != "null" {
				continue
			}
			issues = append(issues, issueFrom(c, owner+"/"+name, repo.Host, raw))
		}
		out, done = httpkit.AppendIssuesWithLimit(out, issues, filter.Limit)
		return !done && len(page) > 0, nil
	})
	if err != nil {
		return nil, fmt.Errorf("forgejo tracker: list %s: %w", repo.Native, err)
	}
	if truncated && !done {
		return nil, fmt.Errorf("%w: %s", ErrTooManyIssues, repo.Native)
	}
	return out, nil
}

// Preflight checks the token of every configured instance with GET /user.
// Success is cached; failures are not, so a later call retries. Every
// instance is checked even after a failure; the first error is returned.
func (t *Tracker) Preflight(ctx context.Context) error {
	return t.preflight.Run(ctx, func(ctx context.Context) error {
		var firstErr error
		for _, h := range t.src.Hosts() {
			c, err := t.src.ClientFor(h.Authority)
			if err == nil {
				var user struct {
					Login string `json:"login"`
				}
				err = c.GetJSON(ctx, "/user", nil, &user)
			}
			if err != nil && firstErr == nil {
				firstErr = fmt.Errorf("forgejo tracker: preflight %s: %w", h.Authority, err)
			}
		}
		return firstErr
	})
}

func issueFrom(c *scmforgejo.Client, repo, host string, raw apiIssue) domain.Issue {
	labels := make([]string, 0, len(raw.Labels))
	for _, l := range raw.Labels {
		labels = append(labels, l.Name)
	}
	assignees := make([]string, 0, len(raw.Assignees))
	for _, a := range raw.Assignees {
		assignees = append(assignees, a.Login)
	}
	out := domain.Issue{
		ID:        domain.TrackerID{Provider: domain.TrackerProviderForgejo, Native: fmt.Sprintf("%s#%d", repo, raw.Number), Host: host},
		Title:     raw.Title,
		Body:      raw.Body,
		State:     mapState(raw.State, labels),
		URL:       c.WebURL(raw.HTMLURL),
		Labels:    labels,
		Assignees: assignees,
	}
	if len(out.Labels) == 0 {
		out.Labels = nil
	}
	if len(out.Assignees) == 0 {
		out.Assignees = nil
	}
	return out
}

func mapState(state string, labels []string) domain.NormalizedIssueState {
	if strings.EqualFold(state, "closed") {
		return domain.IssueDone
	}
	has := func(want string) bool {
		for _, l := range labels {
			if strings.EqualFold(strings.TrimSpace(l), want) {
				return true
			}
		}
		return false
	}
	switch {
	case has("in-review"):
		return domain.IssueInReview
	case has("in-progress"):
		return domain.IssueInProgress
	}
	return domain.IssueOpen
}

func repoPath(owner, repo string) string {
	return "/repos/" + url.PathEscape(owner) + "/" + url.PathEscape(repo)
}

// parseNative accepts "owner/repo#N".
func parseNative(native string) (owner, repo string, number int, err error) {
	path, num, ok := strings.Cut(strings.TrimSpace(native), "#")
	if !ok {
		return "", "", 0, fmt.Errorf("%w: %q has no #number", ErrBadID, native)
	}
	owner, repo, err = parseRepo(path)
	if err != nil {
		return "", "", 0, err
	}
	number, convErr := strconv.Atoi(num)
	if convErr != nil || number <= 0 {
		return "", "", 0, fmt.Errorf("%w: bad issue number %q", ErrBadID, num)
	}
	return owner, repo, number, nil
}

// parseRepo accepts "owner/repo"; Forgejo has no nested namespaces.
func parseRepo(native string) (owner, repo string, err error) {
	parts := strings.Split(strings.TrimSpace(native), "/")
	if len(parts) != 2 {
		return "", "", fmt.Errorf("%w: %q is not owner/repo", ErrBadID, native)
	}
	for _, p := range parts {
		if p == "" || p == "." || p == ".." || strings.ContainsAny(p, " \t\r\n#?") {
			return "", "", fmt.Errorf("%w: %q is not owner/repo", ErrBadID, native)
		}
	}
	return parts[0], parts[1], nil
}
