package forgejo

// Posting the native reviewer's review. AO's reviewer prompt has the reviewer
// build a GitHub-shaped review (event, commit_id, body and inline comments
// anchored by path, line and side). On a Forgejo PR the reviewer hands that
// JSON to `ao review post-forgejo`, which converts it here; and it reads the
// PR's base with `ao review view-forgejo`, because gh cannot reach Forgejo.

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strings"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

// ReviewDraft is a COMMENT review in the shape the reviewer prompt asks for.
type ReviewDraft struct {
	CommitID string
	Body     string
	Comments []ReviewDraftComment
}

// ReviewDraftComment is one inline finding. Line is a line number in the new
// file (Side "RIGHT" or "") or, for a deleted line, in the old file ("LEFT").
type ReviewDraftComment struct {
	Path string
	Line int
	Side string
	Body string
}

// PostedReview is the review Forgejo created.
type PostedReview struct {
	ID  int64
	URL string
}

// PullRequestView is what a reviewer needs to diff a Forgejo PR: its branches,
// their commits, and the merge base to diff from.
type PullRequestView struct {
	Number    int    `json:"number"`
	URL       string `json:"url"`
	Title     string `json:"title"`
	State     string `json:"state"`
	Draft     bool   `json:"draft"`
	Author    string `json:"author"`
	BaseRef   string `json:"baseRef"`
	BaseSHA   string `json:"baseSha"`
	HeadRef   string `json:"headRef"`
	HeadSHA   string `json:"headSha"`
	MergeBase string `json:"mergeBase"`
	Body      string `json:"body"`
}

// PullRequestRef parses a Forgejo PR web URL (/owner/repo/pulls/N) on a
// listed host. Any other URL is refused before a request is made, so a token
// only ever goes to a configured instance.
func (p *Provider) PullRequestRef(raw string) (ports.SCMPRRef, error) {
	ref, err := domain.ParseChangeRequestURL(strings.TrimSpace(raw))
	if err != nil || ref.Provider != domain.ForgejoProvider {
		return ports.SCMPRRef{}, fmt.Errorf("forgejo scm: %q is not a Forgejo pull request URL on a host listed in %s", raw, domain.ForgejoHostsEnv)
	}
	h, ok := p.hostFor(ref.Host)
	if !ok {
		return ports.SCMPRRef{}, fmt.Errorf("forgejo scm: host %q is not listed in %s", ref.Host, domain.ForgejoHostsEnv)
	}
	owner, name, ok := splitOwnerRepo(ref.Repository)
	if !ok {
		return ports.SCMPRRef{}, fmt.Errorf("forgejo scm: %q is not an owner/repo pull request URL", raw)
	}
	return ports.SCMPRRef{
		Repo:   ports.SCMRepo{Provider: domain.ForgejoProvider, Host: h.Authority, Owner: owner, Name: name, Repo: owner + "/" + name},
		Number: ref.Number,
		URL:    ref.URL,
	}, nil
}

type apiCreateReviewComment struct {
	Path        string `json:"path"`
	Body        string `json:"body"`
	NewPosition int    `json:"new_position"`
	OldPosition int    `json:"old_position"`
}

type apiCreateReview struct {
	Event    string                   `json:"event"`
	Body     string                   `json:"body"`
	CommitID string                   `json:"commit_id"`
	Comments []apiCreateReviewComment `json:"comments"`
}

// PostReview creates a COMMENT review on the PR with its inline comments.
// Forgejo anchors an inline comment by line number: new_position for a line
// of the new file, old_position for a deleted line.
func (p *Provider) PostReview(ctx context.Context, ref ports.SCMPRRef, draft ReviewDraft) (PostedReview, error) {
	if err := validatePRRef(ref); err != nil {
		return PostedReview{}, err
	}
	if !headSHAPattern.MatchString(draft.CommitID) {
		return PostedReview{}, errors.New("forgejo scm: review commit_id must be the full head commit SHA")
	}
	if strings.TrimSpace(draft.Body) == "" {
		return PostedReview{}, errors.New("forgejo scm: review body is required")
	}
	req := apiCreateReview{Event: "COMMENT", Body: draft.Body, CommitID: draft.CommitID, Comments: []apiCreateReviewComment{}}
	for i, cm := range draft.Comments {
		if strings.TrimSpace(cm.Path) == "" || cm.Line <= 0 || strings.TrimSpace(cm.Body) == "" {
			return PostedReview{}, fmt.Errorf("forgejo scm: review comment %d needs a path, a positive line and a body", i+1)
		}
		out := apiCreateReviewComment{Path: cm.Path, Body: cm.Body}
		switch strings.ToUpper(cm.Side) {
		case "", "RIGHT":
			out.NewPosition = cm.Line
		case "LEFT":
			out.OldPosition = cm.Line
		default:
			return PostedReview{}, fmt.Errorf("forgejo scm: review comment %d has side %q; use RIGHT or LEFT", i+1, cm.Side)
		}
		req.Comments = append(req.Comments, out)
	}
	c, err := p.clientFor(ref.Repo.Host)
	if err != nil {
		return PostedReview{}, err
	}
	resp, err := c.send(ctx, http.MethodPost, pullPath(ref)+"/reviews", req)
	p.forgetPR(ref)
	if err != nil {
		return PostedReview{}, mutationError(resp.StatusCode, err)
	}
	var created apiReview
	if err := json.Unmarshal(resp.Body, &created); err != nil {
		return PostedReview{}, fmt.Errorf("forgejo scm: decode review: %w", err)
	}
	if created.ID <= 0 {
		return PostedReview{}, errors.New("forgejo scm: review response missing id")
	}
	return PostedReview{ID: created.ID, URL: c.webURL(created.HTMLURL)}, nil
}

// ViewPullRequest reads the PR fresh, bypassing the observer's cache.
func (p *Provider) ViewPullRequest(ctx context.Context, ref ports.SCMPRRef) (PullRequestView, error) {
	if err := validatePRRef(ref); err != nil {
		return PullRequestView{}, err
	}
	c, err := p.clientFor(ref.Repo.Host)
	if err != nil {
		return PullRequestView{}, err
	}
	pr, err := readPR(ctx, c, ref)
	if err != nil {
		return PullRequestView{}, err
	}
	return PullRequestView{
		Number:    pr.Number,
		URL:       c.webURL(pr.HTMLURL),
		Title:     pr.Title,
		State:     pr.State,
		Draft:     pr.Draft,
		Author:    userLogin(pr.User),
		BaseRef:   pr.Base.Ref,
		BaseSHA:   pr.Base.SHA,
		HeadRef:   pr.Head.Ref,
		HeadSHA:   pr.Head.SHA,
		MergeBase: pr.MergeBase,
		Body:      pr.Body,
	}, nil
}
