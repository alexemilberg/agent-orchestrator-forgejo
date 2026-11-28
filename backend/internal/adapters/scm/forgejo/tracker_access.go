package forgejo

import (
	"context"
	"encoding/json"
	"fmt"
	"net/url"
	"sort"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
)

// This file exposes the provider's API access to the Forgejo issue tracker
// (adapters/tracker/forgejo), so both share one host allowlist, token
// routing, redirect guard and error classification.

// ClientFor returns the API client for host's instance, authenticated with
// that host's token. A host that is not a listed Forgejo host returns
// ErrHostNotAllowed and no request is made.
func (p *Provider) ClientFor(host string) (*Client, error) {
	return p.clientFor(host)
}

// Hosts returns the instances the provider may talk to, sorted by hostname.
func (p *Provider) Hosts() []domain.ForgejoHost {
	out := make([]domain.ForgejoHost, 0, len(p.hosts))
	for _, h := range p.hosts {
		out = append(out, h)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Hostname < out[j].Hostname })
	return out
}

// GetJSON GETs path under the API base (e.g. "/repos/o/r/issues/1") and
// decodes the JSON body into out. A 404 is ErrNotFound, 401/403
// ErrAuthFailed, 429 a *RateLimitError.
func (c *Client) GetJSON(ctx context.Context, path string, q url.Values, out any) error {
	resp, err := c.get(ctx, path, q)
	if err != nil {
		return err
	}
	if err := json.Unmarshal(resp.Body, out); err != nil {
		return fmt.Errorf("forgejo: decode %s: %w", path, err)
	}
	return nil
}

// GetPages GETs path and follows Link rel="next" within the instance's API
// for at most 10 pages, calling handle with each page's body; handle returns
// false to stop. truncated is true when the page cap was hit with a next
// page left.
func (c *Client) GetPages(ctx context.Context, path string, q url.Values, handle func(body []byte) (more bool, err error)) (truncated bool, err error) {
	return c.getPages(ctx, path, q, handle)
}

// WebURL makes a link Forgejo reports relative to its web root absolute.
func (c *Client) WebURL(link string) string {
	return c.webURL(link)
}
