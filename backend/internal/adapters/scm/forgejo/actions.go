package forgejo

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

var (
	_ ports.SCMMerger          = (*Provider)(nil)
	_ ports.SCMCommenter       = (*Provider)(nil)
	_ ports.SCMReviewRequester = (*Provider)(nil)
	_ ports.SCMPRStateChanger  = (*Provider)(nil)
	_ ports.SCMReviewResolver  = (*Provider)(nil)
)

// headSHAPattern accepts SHA-1 and SHA-256 object names; Forgejo supports
// both repository formats.
var headSHAPattern = regexp.MustCompile(`^(?:[0-9a-fA-F]{40}|[0-9a-fA-F]{64})$`)

// User-facing reasons for actions Forgejo cannot express through its API.
const (
	reasonResolveThread = "Forgejo has no API to resolve review conversations; resolve them in the Forgejo web UI"
	reasonDraftState    = "Forgejo marks a pull request as a draft only by a \"WIP:\" title prefix; " +
		"add or remove the prefix in the pull request title on Forgejo"
)

// headOutOfDate is Forgejo's message when head_commit_id no longer matches.
const headOutOfDate = "head out of date"

// mergeStyles maps AO merge methods to Forgejo's "Do" values. Forgejo's
// "rebase" rebases the commits onto the base without a merge commit, like
// GitHub's rebase merge.
var mergeStyles = map[ports.SCMMergeMethod]string{
	ports.SCMMergeSquash: "squash",
	ports.SCMMergeMerge:  "merge",
	ports.SCMMergeRebase: "rebase",
}

func validatePRRef(ref ports.SCMPRRef) error {
	if ref.Number <= 0 || strings.TrimSpace(ref.Repo.Owner) == "" || strings.TrimSpace(ref.Repo.Name) == "" {
		return errors.New("forgejo scm: invalid pull request reference")
	}
	return nil
}

func pullPath(ref ports.SCMPRRef) string {
	return repoPath(ref.Repo) + "/pulls/" + strconv.Itoa(ref.Number)
}

// forgetPR drops the cached detail and reviews of a PR the provider just
// changed, so a read right after the mutation sees the new state.
func (p *Provider) forgetPR(ref ports.SCMPRRef) {
	key := prCacheKey(ref.Repo, ref.Number)
	p.prCache.delete(key)
	p.reviewCache.delete(key)
	p.threadMemo.delete(key)
}

// mutationError maps a failed mutation's status to a ports sentinel: 404 is
// an unknown PR (or user), 401/403 a token that may not make the change, and
// 400/405/409/422 Forgejo refusing it.
func mutationError(status int, err error) error {
	switch status {
	case http.StatusNotFound:
		return fmt.Errorf("%w: %w", ports.ErrSCMNotFound, err)
	case http.StatusUnauthorized, http.StatusForbidden:
		return fmt.Errorf("%w: %w", ports.ErrSCMForbidden, err)
	case http.StatusBadRequest, http.StatusMethodNotAllowed, http.StatusConflict, http.StatusUnprocessableEntity:
		return fmt.Errorf("%w: %w", ports.ErrSCMRejected, err)
	default:
		return err
	}
}

// readPR GETs a PR directly, bypassing the observer's per-cycle cache.
func readPR(ctx context.Context, c *Client, ref ports.SCMPRRef) (apiPullRequest, error) {
	resp, err := c.get(ctx, pullPath(ref), nil)
	if err != nil {
		return apiPullRequest{}, err
	}
	var pr apiPullRequest
	if err := json.Unmarshal(resp.Body, &pr); err != nil {
		return apiPullRequest{}, fmt.Errorf("forgejo scm: decode PR: %w", err)
	}
	return pr, nil
}

// ---------------------------------------------------------------------------
// Merge
// ---------------------------------------------------------------------------

// MergePullRequest merges the PR with Forgejo's merge endpoint.
// head_commit_id is the compare-and-swap guard: Forgejo refuses with 409
// "head out of date" when the PR head has moved. The endpoint returns no
// body, so the merge commit is read from the PR afterwards.
func (p *Provider) MergePullRequest(ctx context.Context, request ports.SCMMergeRequest) (ports.SCMMergeResult, error) {
	if err := validatePRRef(request.PR); err != nil {
		return ports.SCMMergeResult{}, err
	}
	style, ok := mergeStyles[request.Method]
	if !ok {
		return ports.SCMMergeResult{}, fmt.Errorf("forgejo scm: unsupported merge method %q", request.Method)
	}
	expectedHead := strings.ToLower(strings.TrimSpace(request.ExpectedHeadSHA))
	if !headSHAPattern.MatchString(expectedHead) {
		return ports.SCMMergeResult{}, errors.New("forgejo scm: invalid expected head sha")
	}
	c, err := p.clientFor(request.PR.Repo.Host)
	if err != nil {
		return ports.SCMMergeResult{}, err
	}
	resp, err := c.send(ctx, http.MethodPost, pullPath(request.PR)+"/merge", struct {
		Do           string `json:"Do"`
		HeadCommitID string `json:"head_commit_id"`
	}{Do: style, HeadCommitID: expectedHead})
	p.forgetPR(request.PR)
	if err != nil {
		return ports.SCMMergeResult{}, mergeError(ctx, c, request.PR, expectedHead, resp.StatusCode, err)
	}

	// The merge happened; failing to read its commit back must not report
	// it as failed.
	pr, err := readPR(ctx, c, request.PR)
	if err != nil {
		p.logger.Warn("forgejo scm: merged, but reading the merge commit failed", "pr", request.PR.Number, "repo", request.PR.Repo.Repo, "err", err)
		return ports.SCMMergeResult{}, nil
	}
	sha := ""
	if pr.MergeCommitSHA != nil {
		sha = strings.TrimSpace(*pr.MergeCommitSHA)
	}
	return ports.SCMMergeResult{MergeCommitSHA: sha}, nil
}

// mergeError classifies a refused merge. Forgejo answers 409 both for a
// stale head_commit_id and for merge conflicts, so a 409 without the
// head-out-of-date message is checked against the live head.
func mergeError(ctx context.Context, c *Client, ref ports.SCMPRRef, expectedHead string, status int, err error) error {
	switch status {
	case http.StatusNotFound:
		return fmt.Errorf("%w: %w", ports.ErrSCMNotFound, err)
	case http.StatusUnauthorized, http.StatusForbidden:
		return fmt.Errorf("%w: %w", ports.ErrSCMForbidden, err)
	case http.StatusMethodNotAllowed:
		return fmt.Errorf("%w: %w", ports.ErrSCMNotMergeable, err)
	case http.StatusConflict:
		if strings.Contains(err.Error(), headOutOfDate) {
			return fmt.Errorf("%w: %w", ports.ErrSCMHeadChanged, err)
		}
		if pr, readErr := readPR(ctx, c, ref); readErr == nil && !strings.EqualFold(pr.Head.SHA, expectedHead) {
			return fmt.Errorf("%w: %w", ports.ErrSCMHeadChanged, err)
		}
		return fmt.Errorf("%w: %w", ports.ErrSCMNotMergeable, err)
	case http.StatusBadRequest, http.StatusUnprocessableEntity:
		return fmt.Errorf("%w: %w", ports.ErrSCMRejected, err)
	default:
		return err
	}
}

// ---------------------------------------------------------------------------
// Comments
// ---------------------------------------------------------------------------

// apiComment is an issue (conversation) comment.
type apiComment struct {
	ID        int64      `json:"id"`
	Body      string     `json:"body"`
	HTMLURL   string     `json:"html_url"`
	User      *apiUser   `json:"user"`
	CreatedAt *time.Time `json:"created_at"`
}

// PostComment posts a top-level conversation comment, or, with a ThreadID,
// a reply in that review conversation. AO's thread ID is the conversation's
// first comment; the reply is added to that comment's review at the same
// file and line, which is how Forgejo's own "Reply" groups it.
func (p *Provider) PostComment(ctx context.Context, request ports.SCMCommentRequest) (ports.SCMCommentResult, error) {
	if err := validatePRRef(request.PR); err != nil {
		return ports.SCMCommentResult{}, err
	}
	if strings.TrimSpace(request.Body) == "" {
		return ports.SCMCommentResult{}, errors.New("forgejo scm: comment body is required")
	}
	c, err := p.clientFor(request.PR.Repo.Host)
	if err != nil {
		return ports.SCMCommentResult{}, err
	}
	var posted apiComment
	if threadID := strings.TrimSpace(request.ThreadID); threadID != "" {
		posted, err = p.replyInThread(ctx, c, request.PR, threadID, request.Body)
	} else {
		posted, err = postIssueComment(ctx, c, request.PR, request.Body)
	}
	p.forgetPR(request.PR)
	if err != nil {
		return ports.SCMCommentResult{}, err
	}
	if posted.ID <= 0 {
		return ports.SCMCommentResult{}, errors.New("forgejo scm: comment response missing id")
	}
	body := posted.Body
	if body == "" {
		body = request.Body
	}
	author := userLogin(posted.User)
	return ports.SCMCommentResult{
		ID:        providerID(posted.ID),
		URL:       c.webURL(posted.HTMLURL),
		Author:    author,
		IsBot:     isBotLogin(author),
		Body:      body,
		CreatedAt: safeTime(posted.CreatedAt),
	}, nil
}

func postIssueComment(ctx context.Context, c *Client, ref ports.SCMPRRef, body string) (apiComment, error) {
	path := repoPath(ref.Repo) + "/issues/" + strconv.Itoa(ref.Number) + "/comments"
	resp, err := c.send(ctx, http.MethodPost, path, struct {
		Body string `json:"body"`
	}{Body: body})
	if err != nil {
		return apiComment{}, mutationError(resp.StatusCode, err)
	}
	var cm apiComment
	if err := json.Unmarshal(resp.Body, &cm); err != nil {
		return apiComment{}, fmt.Errorf("forgejo scm: decode comment response: %w", err)
	}
	return cm, nil
}

func (p *Provider) replyInThread(ctx context.Context, c *Client, ref ports.SCMPRRef, threadID, body string) (apiComment, error) {
	rootID, err := strconv.ParseInt(threadID, 10, 64)
	if err != nil || rootID <= 0 {
		return apiComment{}, fmt.Errorf("%w: forgejo review thread id %q is not a comment id", ports.ErrSCMNotFound, threadID)
	}
	root, err := p.findReviewComment(ctx, c, ref, rootID)
	if err != nil {
		return apiComment{}, err
	}
	path := pullPath(ref) + "/reviews/" + strconv.FormatInt(root.ReviewID, 10) + "/comments"
	resp, err := c.send(ctx, http.MethodPost, path, struct {
		Body        string `json:"body"`
		Path        string `json:"path"`
		NewPosition int    `json:"new_position"`
		OldPosition int    `json:"old_position"`
	}{Body: body, Path: root.Path, NewPosition: root.Position, OldPosition: root.OriginalPosition})
	if err != nil {
		return apiComment{}, mutationError(resp.StatusCode, err)
	}
	var cm apiReviewComment
	if err := json.Unmarshal(resp.Body, &cm); err != nil {
		return apiComment{}, fmt.Errorf("forgejo scm: decode review comment response: %w", err)
	}
	return apiComment{ID: cm.ID, Body: cm.Body, HTMLURL: cm.HTMLURL, User: cm.User, CreatedAt: cm.CreatedAt}, nil
}

// findReviewComment finds an inline comment of the PR by ID. Forgejo has no
// lookup by comment ID for review comments, so it walks the PR's reviews,
// newest first, as FetchReviewThreads does.
func (p *Provider) findReviewComment(ctx context.Context, c *Client, ref ports.SCMPRRef, id int64) (apiReviewComment, error) {
	reviews, err := p.fetchReviews(ctx, c, ref.Repo, ref.Number, false)
	if err != nil {
		return apiReviewComment{}, mutationError(statusOf(err), err)
	}
	fetches := 0
	for i := len(reviews) - 1; i >= 0; i-- {
		r := reviews[i]
		if r.CommentsCount == 0 {
			continue
		}
		if fetches == maxReviewCommentFetches {
			break
		}
		fetches++
		resp, err := c.get(ctx, pullPath(ref)+"/reviews/"+strconv.FormatInt(r.ID, 10)+"/comments", nil)
		if err != nil {
			return apiReviewComment{}, fmt.Errorf("forgejo scm: fetch review %d comments: %w", r.ID, err)
		}
		var comments []apiReviewComment
		if err := json.Unmarshal(resp.Body, &comments); err != nil {
			return apiReviewComment{}, fmt.Errorf("forgejo scm: decode review comments: %w", err)
		}
		for _, cm := range comments {
			if cm.ID != id {
				continue
			}
			if cm.ReviewID == 0 {
				cm.ReviewID = r.ID
			}
			if cm.Path == "" || (cm.Position == 0 && cm.OriginalPosition == 0) {
				return apiReviewComment{}, fmt.Errorf("%w: forgejo review comment %d has no file position", ports.ErrSCMRejected, id)
			}
			return cm, nil
		}
	}
	return apiReviewComment{}, fmt.Errorf("%w: forgejo review thread %d", ports.ErrSCMNotFound, id)
}

// statusOf recovers a 404 from a client read error, the only status a
// lookup needs to tell apart.
func statusOf(err error) int {
	if errors.Is(err, ErrNotFound) {
		return http.StatusNotFound
	}
	return 0
}

// ---------------------------------------------------------------------------
// Review requests and threads
// ---------------------------------------------------------------------------

// RequestReview asks Forgejo to request a review from Reviewer. Forgejo
// takes usernames directly; requesting someone already requested is a no-op.
func (p *Provider) RequestReview(ctx context.Context, request ports.SCMReviewRequest) error {
	if err := validatePRRef(request.PR); err != nil {
		return err
	}
	reviewer := strings.TrimSpace(strings.TrimPrefix(strings.TrimSpace(request.Reviewer), "@"))
	if reviewer == "" {
		return errors.New("forgejo scm: reviewer is required")
	}
	c, err := p.clientFor(request.PR.Repo.Host)
	if err != nil {
		return err
	}
	resp, err := c.send(ctx, http.MethodPost, pullPath(request.PR)+"/requested_reviewers", struct {
		Reviewers []string `json:"reviewers"`
	}{Reviewers: []string{reviewer}})
	p.forgetPR(request.PR)
	if err != nil {
		return mutationError(resp.StatusCode, err)
	}
	return nil
}

// ResolveReviewThread is unsupported: Forgejo's API reports who resolved a
// conversation but has no endpoint to resolve one (checked on 14.0.3 and
// 17.0.2).
func (p *Provider) ResolveReviewThread(context.Context, ports.SCMReviewResolveRequest) error {
	return &ports.SCMUnsupportedError{Reason: reasonResolveThread}
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

// ChangePullRequestState closes or reopens a PR. Forgejo answers 201 with
// the PR even when it ignores the change, so the returned state is checked.
// Ready and draft are unsupported: Forgejo drafts are only a title prefix.
func (p *Provider) ChangePullRequestState(ctx context.Context, request ports.SCMPRStateRequest) error {
	if err := validatePRRef(request.PR); err != nil {
		return err
	}
	var want string
	switch request.Action {
	case ports.SCMPRClose:
		want = "closed"
	case ports.SCMPRReopen:
		want = "open"
	case ports.SCMPRReady, ports.SCMPRDraft:
		return &ports.SCMUnsupportedError{Reason: reasonDraftState}
	default:
		return fmt.Errorf("forgejo scm: unknown pull request state action %q", request.Action)
	}
	c, err := p.clientFor(request.PR.Repo.Host)
	if err != nil {
		return err
	}
	resp, err := c.send(ctx, http.MethodPatch, pullPath(request.PR), struct {
		State string `json:"state"`
	}{State: want})
	p.forgetPR(request.PR)
	if err != nil {
		return mutationError(resp.StatusCode, err)
	}
	var pr apiPullRequest
	if err := json.Unmarshal(resp.Body, &pr); err != nil {
		return fmt.Errorf("forgejo scm: decode pull request state response: %w", err)
	}
	if pr.Merged {
		return fmt.Errorf("%w: pull request is already merged", ports.ErrSCMRejected)
	}
	if pr.State != want {
		return fmt.Errorf("%w: pull request state is %q, want %q", ports.ErrSCMRejected, pr.State, want)
	}
	return nil
}
