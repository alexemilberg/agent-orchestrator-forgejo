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

func newReviewForgejoCommands() []*cobra.Command {
	return []*cobra.Command{newReviewPostForgejoCommand(), newReviewViewForgejoCommand()}
}

// forgejoReviewRequest is post-forgejo's stdin: the PR's web URL and the same
// review JSON the prompt gives a GitHub reviewer.
type forgejoReviewRequest struct {
	PR     string `json:"pr"`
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

func newReviewPostForgejoCommand() *cobra.Command {
	return &cobra.Command{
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
