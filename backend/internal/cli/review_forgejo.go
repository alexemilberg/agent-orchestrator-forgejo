package cli

// forgejo: this file is fork-only. The native reviewer posts its review with
// gh, which cannot reach a Forgejo instance. On a Forgejo PR the reviewer
// prompt (review/prompt_forgejo.go) uses these two fixed commands instead:
// view-forgejo replaces `gh pr view` for the PR's base and head, and
// post-forgejo replaces the `gh api .../reviews` POST. Both read the Forgejo
// hosts and token from the environment the reviewer inherits from the daemon,
// and only ever call a host listed in AO_FORGEJO_HOSTS.

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/url"
	"os"
	"strings"

	"github.com/spf13/cobra"

	"github.com/aoagents/agent-orchestrator/backend/internal/adapters/scm/forgejo"
	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

// forgejoReviewer is the part of the Forgejo provider the commands use.
type forgejoReviewer interface {
	PullRequestRef(raw string) (ports.SCMPRRef, error)
	PostReview(ctx context.Context, ref ports.SCMPRRef, draft forgejo.ReviewDraft) (forgejo.PostedReview, error)
	ViewPullRequest(ctx context.Context, ref ports.SCMPRRef) (forgejo.PullRequestView, error)
}

// newForgejoReviewer builds the provider from the environment; tests replace it.
var newForgejoReviewer = func() (forgejoReviewer, error) {
	p, err := forgejo.NewProviderFromEnv(slog.New(slog.DiscardHandler))
	if errors.Is(err, forgejo.ErrNoToken) {
		return nil, fmt.Errorf("no Forgejo token in this environment: set AO_FORGEJO_TOKEN (or %s) and list the host in %s", forgejo.HostTokensEnv, domain.ForgejoHostsEnv)
	}
	if err != nil {
		return nil, err
	}
	return p, nil
}

func newReviewForgejoCommands(ctx *commandContext) []*cobra.Command {
	return []*cobra.Command{newReviewPostForgejoCommand(ctx), newReviewViewForgejoCommand()}
}

// forgejoReviewRequest is post-forgejo's stdin: the PR's web URL and the same
// review JSON the prompt gives a GitHub reviewer. A Codex reviewer also sends
// its run ID, like post-github's envelope.
type forgejoReviewRequest struct {
	PR     string `json:"pr"`
	RunID  string `json:"runId"`
	Review struct {
		Event    string `json:"event"`
		CommitID string `json:"commit_id"`
		Body     string `json:"body"`
		Comments []struct {
			Path string `json:"path"`
			Line int    `json:"line"`
			Side string `json:"side"`
			Body string `json:"body"`
		} `json:"comments"`
	} `json:"review"`
}

func newReviewPostForgejoCommand(ctx *commandContext) *cobra.Command {
	var session string
	cmd := &cobra.Command{
		Use:    "post-forgejo",
		Short:  "Post a Forgejo pull request review from JSON on stdin",
		Hidden: true,
		Args:   cobra.NoArgs,
		RunE: func(cmd *cobra.Command, _ []string) error {
			var request forgejoReviewRequest
			if err := json.NewDecoder(cmd.InOrStdin()).Decode(&request); err != nil {
				return fmt.Errorf("read Forgejo review: %w", err)
			}
			if request.Review.Event != "COMMENT" {
				return errors.New(`expected a Forgejo review with "event": "COMMENT"`)
			}
			// The same run guard as post-github (review.go): a Codex reviewer,
			// a run ID or an explicit --session (even empty) opts in.
			explicit := cmd.Flags().Changed("session")
			if explicit || request.RunID != "" || os.Getenv("AO_REVIEW_HARNESS") == string(domain.ReviewerCodex) {
				worker := strings.TrimSpace(os.Getenv("AO_REVIEW_WORKER_SESSION_ID"))
				if explicit {
					requested := strings.TrimSpace(session)
					if worker != "" && requested != "" && requested != worker {
						return errors.New("check review run before posting: --session does not match the reviewer worker")
					}
					worker = requested
				}
				if err := ctx.checkForgejoReviewPostRun(cmd.Context(), worker, request.RunID, request.PR, request.Review.CommitID); err != nil {
					return fmt.Errorf("check review run before posting: %w", err)
				}
			}
			draft := forgejo.ReviewDraft{CommitID: request.Review.CommitID, Body: request.Review.Body}
			for _, c := range request.Review.Comments {
				draft.Comments = append(draft.Comments, forgejo.ReviewDraftComment{Path: c.Path, Line: c.Line, Side: c.Side, Body: c.Body})
			}
			p, err := newForgejoReviewer()
			if err != nil {
				return err
			}
			ref, err := p.PullRequestRef(request.PR)
			if err != nil {
				return err
			}
			posted, err := p.PostReview(cmd.Context(), ref, draft)
			if err != nil {
				return err
			}
			// Like `gh api ... --jq .id`: the review id alone, for --review-id.
			_, err = fmt.Fprintln(cmd.OutOrStdout(), posted.ID)
			return err
		},
	}
	cmd.Flags().StringVar(&session, "session", "", "Worker session ID for the review run")
	return cmd
}

// checkForgejoReviewPostRun is checkReviewPostRun (review.go) for a Forgejo
// PR: the run must be active and its PR URL and commit must match the post.
func (c *commandContext) checkForgejoReviewPostRun(ctx context.Context, worker, runID, prURL, commitID string) error {
	if worker == "" || runID == "" || commitID == "" {
		return errors.New("review worker, runId and commit_id are required")
	}
	var res struct {
		Runs []reviewRun `json:"runs"`
	}
	if err := c.getJSON(ctx, "sessions/"+url.PathEscape(worker)+"/reviews", &res); err != nil {
		return err
	}
	for _, run := range res.Runs {
		if run.ID != runID || run.SessionID != worker {
			continue
		}
		switch domain.ReviewRunStatus(run.Status) {
		case domain.ReviewRunLaunching, domain.ReviewRunRunning:
			if !sameForgejoPR(run.PRURL, prURL) || !strings.EqualFold(run.TargetSHA, commitID) {
				return fmt.Errorf("review does not match the Forgejo PR and commit for run %q", runID)
			}
			return nil
		}
		break
	}
	return fmt.Errorf("review run %q is not active; skip this task", runID)
}

// sameForgejoPR compares two PR web URLs by host and path.
func sameForgejoPR(a, b string) bool {
	ua, errA := url.Parse(strings.TrimSpace(a))
	ub, errB := url.Parse(strings.TrimSpace(b))
	if errA != nil || errB != nil || ua.Host == "" {
		return false
	}
	return strings.EqualFold(ua.Host, ub.Host) &&
		strings.EqualFold(strings.TrimSuffix(ua.Path, "/"), strings.TrimSuffix(ub.Path, "/"))
}

func newReviewViewForgejoCommand() *cobra.Command {
	return &cobra.Command{
		Use:    "view-forgejo <pr-url>",
		Short:  "Print a Forgejo pull request's branches, commits and merge base as JSON",
		Hidden: true,
		Args:   cobra.ExactArgs(1),
		RunE: func(cmd *cobra.Command, args []string) error {
			p, err := newForgejoReviewer()
			if err != nil {
				return err
			}
			ref, err := p.PullRequestRef(strings.TrimSpace(args[0]))
			if err != nil {
				return err
			}
			view, err := p.ViewPullRequest(cmd.Context(), ref)
			if err != nil {
				return err
			}
			return writeJSON(cmd.OutOrStdout(), view)
		},
	}
}
