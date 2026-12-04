package forgejo

import (
	"context"
	"encoding/json"
	"fmt"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

// The PR view shows a bounded sample of these slow-changing fields, as the
// GitHub adapter reads them.
const (
	detailsLabelLimit    = 20
	detailsReviewerLimit = 20
	detailsCommitLimit   = 50
)

type apiLabel struct {
	Name  string `json:"name"`
	Color string `json:"color"`
}

type apiTeam struct {
	Name string `json:"name"`
}

// apiPRCommit is one entry of GET /pulls/{index}/commits.
type apiPRCommit struct {
	SHA    string   `json:"sha"`
	Author *apiUser `json:"author"`
	Commit struct {
		Message string `json:"message"`
		Author  struct {
			Name string     `json:"name"`
			Date *time.Time `json:"date"`
		} `json:"author"`
		Committer struct {
			Date *time.Time `json:"date"`
		} `json:"committer"`
	} `json:"commit"`
	Created *time.Time `json:"created"`
}

// apiConversationComment is an issue comment as listed on a PR. Comments
// migrated from another forge carry original_author instead of a local user.
type apiConversationComment struct {
	apiComment
	OriginalAuthor string `json:"original_author"`
}

// fetchDetails reads the PR's description, labels, requested reviewers,
// commits and conversation comments. The first three come with the PR itself;
// commits and comments cost one listing each.
func (p *Provider) fetchDetails(ctx context.Context, c *Client, repo ports.SCMRepo, pr *apiPullRequest) (*domain.PullRequestDetails, error) {
	details := detailsFromPR(pr)
	commits, total, err := fetchPRCommits(ctx, c, repo, pr.Number)
	if err != nil {
		return nil, err
	}
	details.Commits, details.CommitCount = commits, total
	conversation, err := fetchConversation(ctx, c, repo, pr.Number)
	if err != nil {
		return nil, err
	}
	details.Conversation = conversation
	return details, nil
}

// detailsFromPR maps the details a PR payload carries, with commits and
// conversation left empty.
func detailsFromPR(pr *apiPullRequest) *domain.PullRequestDetails {
	description, truncated := truncateUTF8(pr.Body, domain.MaxPullRequestDescriptionBytes)
	details := &domain.PullRequestDetails{
		Description:          description,
		DescriptionTruncated: truncated,
		Labels:               []domain.PullRequestLabel{},
		RequestedReviewers:   []domain.PullRequestRequestedReviewer{},
		Commits:              []domain.PullRequestCommit{},
		Conversation:         []domain.PullRequestConversationComment{},
	}
	for _, label := range pr.Labels {
		if len(details.Labels) == detailsLabelLimit {
			break
		}
		if name := strings.TrimSpace(label.Name); name != "" {
			// Forgejo reports colors with or without the "#", by version.
			details.Labels = append(details.Labels, domain.PullRequestLabel{Name: name, Color: strings.TrimPrefix(strings.TrimSpace(label.Color), "#")})
		}
	}
	for _, user := range pr.RequestedReviewers {
		if len(details.RequestedReviewers) == detailsReviewerLimit {
			break
		}
		if login := strings.TrimSpace(user.Login); login != "" {
			details.RequestedReviewers = append(details.RequestedReviewers, domain.PullRequestRequestedReviewer{Login: login, AvatarURL: user.AvatarURL})
		}
	}
	for _, team := range pr.RequestedTeams {
		if len(details.RequestedReviewers) == detailsReviewerLimit {
			break
		}
		if name := strings.TrimSpace(team.Name); name != "" {
			details.RequestedReviewers = append(details.RequestedReviewers, domain.PullRequestRequestedReviewer{Login: name, IsTeam: true})
		}
	}
	return details
}

// fetchPRCommits reads the newest detailsCommitLimit commits on the PR's
// branch, oldest first, and the branch's total from X-Total-Count. Forgejo
// lists a PR's commits newest first, as git log does, so the first page is
// the newest. Signature verification and file lists are skipped: neither is
// shown, and both are slow on large PRs.
func fetchPRCommits(ctx context.Context, c *Client, repo ports.SCMRepo, number int) ([]domain.PullRequestCommit, int, error) {
	q := url.Values{
		"limit":        {strconv.Itoa(detailsCommitLimit)},
		"verification": {"false"},
		"files":        {"false"},
	}
	resp, err := c.do(ctx, c.url(repoPath(repo)+"/pulls/"+strconv.Itoa(number)+"/commits", q), "")
	if err != nil {
		return nil, 0, fmt.Errorf("forgejo scm: read PR commits: %w", err)
	}
	var page []apiPRCommit
	if err := json.Unmarshal(resp.Body, &page); err != nil {
		return nil, 0, fmt.Errorf("forgejo scm: decode PR commits: %w", err)
	}
	commits := make([]domain.PullRequestCommit, 0, len(page))
	for _, pc := range page {
		if len(commits) == detailsCommitLimit {
			break
		}
		sha := strings.TrimSpace(pc.SHA)
		if sha == "" {
			continue
		}
		author := userLogin(pc.Author)
		if author == "" {
			author = pc.Commit.Author.Name
		}
		commits = append(commits, domain.PullRequestCommit{
			SHA:         sha,
			Headline:    commitHeadline(pc.Commit.Message),
			Author:      author,
			CommittedAt: firstTime(pc.Commit.Committer.Date, pc.Commit.Author.Date, pc.Created),
		})
	}
	slices.Reverse(commits)
	return commits, max(resp.TotalCount, len(commits)), nil
}

// fetchConversation reads the PR's top-level conversation comments and keeps
// the newest domain.MaxPullRequestConversationComments, oldest first. Forgejo
// lists issue comments oldest first; review comments are not among them.
func fetchConversation(ctx context.Context, c *Client, repo ports.SCMRepo, number int) ([]domain.PullRequestConversationComment, error) {
	var out []domain.PullRequestConversationComment
	_, err := c.getPages(ctx, repoPath(repo)+"/issues/"+strconv.Itoa(number)+"/comments", nil, func(body []byte) (bool, error) {
		var page []apiConversationComment
		if err := json.Unmarshal(body, &page); err != nil {
			return false, fmt.Errorf("forgejo scm: decode PR comments: %w", err)
		}
		for _, cm := range page {
			if cm.ID <= 0 {
				continue
			}
			author := userLogin(cm.User)
			if author == "" {
				author = strings.TrimSpace(cm.OriginalAuthor)
			}
			text, _ := truncateUTF8(cm.Body, domain.MaxPullRequestCommentBodyBytes)
			out = append(out, domain.PullRequestConversationComment{
				ID:        providerID(cm.ID),
				Author:    author,
				IsBot:     isBotLogin(author),
				Body:      text,
				URL:       c.webURL(cm.HTMLURL),
				CreatedAt: safeTime(cm.CreatedAt),
			})
		}
		if extra := len(out) - domain.MaxPullRequestConversationComments; extra > 0 {
			out = slices.Delete(out, 0, extra)
		}
		return len(page) > 0, nil
	})
	if err != nil {
		return nil, fmt.Errorf("forgejo scm: read PR comments: %w", err)
	}
	if out == nil {
		out = []domain.PullRequestConversationComment{}
	}
	return out, nil
}

// commitHeadline is a commit message's first line.
func commitHeadline(message string) string {
	headline, _, _ := strings.Cut(strings.TrimLeft(message, "\r\n"), "\n")
	return strings.TrimSpace(headline)
}

func firstTime(times ...*time.Time) time.Time {
	for _, t := range times {
		if t != nil && !t.IsZero() {
			return *t
		}
	}
	return time.Time{}
}

// truncateUTF8 cuts s to at most limit bytes without splitting a UTF-8
// character.
func truncateUTF8(s string, limit int) (string, bool) {
	if len(s) <= limit {
		return s, false
	}
	cut := limit
	for cut > 0 && !utf8.RuneStart(s[cut]) {
		cut--
	}
	return s[:cut], true
}
