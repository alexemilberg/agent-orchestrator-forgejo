package forgejo

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"time"
)

const (
	apiPath              = "/api/v1"
	defaultHTTPTimeout   = 30 * time.Second
	defaultUserAgent     = "ao-forgejo-scm/1"
	cacheMaxEntries      = 512
	errorBodyMaxBytes    = 4096
	responseBodyMaxBytes = 16 << 20
	errorMessageMaxChars = 200
	maxPaginationPages   = 10
	maxRedirects         = 10
)

var (
	// ErrNotFound is returned for a 404.
	ErrNotFound = errors.New("forgejo scm: not found")
	// ErrRateLimited matches every *RateLimitError via errors.Is.
	ErrRateLimited = errors.New("forgejo scm: rate limited")
	// ErrPaginationURLRejected is returned when a Link: rel="next" URL leaves
	// the client's scheme, host or API path. The URL is not followed.
	ErrPaginationURLRejected = errors.New("forgejo scm: pagination URL rejected")
	// ErrRedirectRejected is returned when the server redirects to another
	// scheme or host. The redirect is not followed.
	ErrRedirectRejected = errors.New("forgejo scm: redirect to another origin rejected")
	// ErrResponseTooLarge is returned when a body exceeds responseBodyMaxBytes.
	ErrResponseTooLarge = errors.New("forgejo scm: response too large")
)

// RateLimitError is a 429 response. It satisfies the observer's
// rate-limit interface (GetRetryAfter / GetResetAt).
type RateLimitError struct {
	RetryAfter time.Duration
	ResetAt    time.Time
	Message    string
}

func (e *RateLimitError) Error() string {
	msg := "forgejo scm: rate limited"
	if e.Message != "" {
		msg += ": " + e.Message
	}
	if e.RetryAfter > 0 {
		msg += fmt.Sprintf(" (retry after %s)", e.RetryAfter)
	}
	return msg
}

// Is makes errors.Is(err, ErrRateLimited) true.
func (e *RateLimitError) Is(target error) bool { return target == ErrRateLimited }

// GetRetryAfter returns the Retry-After hint, zero when absent.
func (e *RateLimitError) GetRetryAfter() time.Duration { return e.RetryAfter }

// GetResetAt returns the reset time, zero when absent.
func (e *RateLimitError) GetResetAt() time.Time { return e.ResetAt }

// response is the normalised result of one GET.
type response struct {
	StatusCode  int
	NotModified bool
	ETag        string
	Body        []byte
	Link        string
	// TotalCount is the X-Total-Count header Forgejo sends on paginated
	// lists, -1 when absent or unparsable.
	TotalCount int
}

// ClientOptions configures a Client for one Forgejo instance.
type ClientOptions struct {
	// HTTPClient is copied; its CheckRedirect is replaced by a same-origin
	// guard. Nil uses a client with a 30s timeout.
	HTTPClient *http.Client
	// Token authenticates requests. Nil sends unauthenticated requests.
	Token TokenSource
	// BaseURL is the instance's web root, e.g. "https://codeberg.org".
	BaseURL   string
	UserAgent string
	// Clock is used for Retry-After dates. Nil uses time.Now.
	Clock func() time.Time
}

// Client wraps one instance's REST API v1.
type Client struct {
	http      *http.Client
	tokens    TokenSource
	apiBase   *url.URL
	userAgent string
	now       func() time.Time

	mu     sync.Mutex
	etags  map[string]string
	bodies map[string][]byte
	order  []string
}

// NewClient creates a client for the instance at opts.BaseURL.
func NewClient(opts ClientOptions) (*Client, error) {
	base, err := url.Parse(strings.TrimRight(opts.BaseURL, "/") + apiPath)
	if err != nil || (base.Scheme != "https" && base.Scheme != "http") || base.Host == "" || base.User != nil {
		return nil, fmt.Errorf("forgejo scm: invalid base URL %q", opts.BaseURL)
	}
	hc := &http.Client{Timeout: defaultHTTPTimeout}
	if opts.HTTPClient != nil {
		copied := *opts.HTTPClient
		hc = &copied
	}
	hc.CheckRedirect = sameOriginRedirect
	ua := opts.UserAgent
	if ua == "" {
		ua = defaultUserAgent
	}
	now := opts.Clock
	if now == nil {
		now = time.Now
	}
	return &Client{
		http:      hc,
		tokens:    opts.Token,
		apiBase:   base,
		userAgent: ua,
		now:       now,
		etags:     map[string]string{},
		bodies:    map[string][]byte{},
	}, nil
}

func sameOriginRedirect(req *http.Request, via []*http.Request) error {
	if len(via) >= maxRedirects {
		return fmt.Errorf("forgejo scm: stopped after %d redirects", maxRedirects)
	}
	first := via[0].URL
	if !strings.EqualFold(req.URL.Scheme, first.Scheme) || !strings.EqualFold(req.URL.Host, first.Host) {
		return fmt.Errorf("%w: %s", ErrRedirectRejected, req.URL.Host)
	}
	return nil
}

// get performs a GET through the client's ETag cache: a cached validator is
// sent as If-None-Match and a 304 replays the cached body.
func (c *Client) get(ctx context.Context, path string, q url.Values) (response, error) {
	u := c.url(path, q)
	c.mu.Lock()
	etag, body := c.etags[u], c.bodies[u]
	c.mu.Unlock()
	if body == nil {
		etag = ""
	}
	resp, err := c.do(ctx, u, etag)
	if err != nil {
		return resp, err
	}
	if resp.NotModified {
		if etag == "" {
			return response{StatusCode: resp.StatusCode}, fmt.Errorf("forgejo scm: GET %s returned 304 without a cached body", path)
		}
		resp.Body = bytes.Clone(body)
		return resp, nil
	}
	if resp.ETag != "" {
		c.storeCacheEntry(u, resp.ETag, resp.Body)
	}
	return resp, nil
}

// getPages GETs path and follows Link: rel="next" for up to
// maxPaginationPages pages, calling handle with each page's body; handle
// returns false to stop early. truncated is true when the page cap was hit
// while a next page remained. Pages bypass the ETag cache.
func (c *Client) getPages(ctx context.Context, path string, q url.Values, handle func(body []byte) (more bool, err error)) (truncated bool, err error) {
	next := c.url(path, q)
	for page := 0; page < maxPaginationPages; page++ {
		resp, err := c.do(ctx, next, "")
		if err != nil {
			return false, err
		}
		more, err := handle(resp.Body)
		if err != nil {
			return false, err
		}
		if !more {
			return false, nil
		}
		link := parseNextLink(resp.Link)
		if link == "" {
			return false, nil
		}
		if next, err = c.resolvePageURL(link); err != nil {
			return false, err
		}
	}
	return true, nil
}

func (c *Client) do(ctx context.Context, rawURL, etag string) (response, error) {
	return c.doRequest(ctx, http.MethodGet, rawURL, etag, nil)
}

// send performs a mutation (POST, PATCH) with payload encoded as a JSON
// body; a nil payload sends no body. Mutations bypass the ETag cache. On an
// HTTP error the returned response still carries the status code, so callers
// can map it to a ports sentinel.
func (c *Client) send(ctx context.Context, method, path string, payload any) (response, error) {
	var body []byte
	if payload != nil {
		b, err := json.Marshal(payload)
		if err != nil {
			return response{}, fmt.Errorf("forgejo scm: encode %s %s: %w", method, path, err)
		}
		body = b
	}
	return c.doRequest(ctx, method, c.url(path, nil), "", body)
}

func (c *Client) doRequest(ctx context.Context, method, rawURL, etag string, payload []byte) (response, error) {
	var reqBody io.Reader = http.NoBody
	if payload != nil {
		reqBody = bytes.NewReader(payload)
	}
	req, err := http.NewRequestWithContext(ctx, method, rawURL, reqBody)
	if err != nil {
		return response{}, err
	}
	if err := c.authorize(ctx, req); err != nil {
		return response{}, err
	}
	req.Header.Set("Accept", "application/json")
	req.Header.Set("User-Agent", c.userAgent)
	if payload != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if etag != "" {
		req.Header.Set("If-None-Match", etag)
	}
	resp, err := c.http.Do(req)
	if err != nil {
		return response{}, err
	}
	defer func() { _ = resp.Body.Close() }()

	if resp.StatusCode == http.StatusNotModified {
		return response{StatusCode: resp.StatusCode, NotModified: true, ETag: firstNonEmpty(resp.Header.Get("ETag"), etag)}, nil
	}
	if resp.StatusCode >= 400 {
		body, _ := io.ReadAll(io.LimitReader(resp.Body, errorBodyMaxBytes))
		return response{StatusCode: resp.StatusCode}, classifyError(resp, body, c.now())
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, responseBodyMaxBytes+1))
	if err != nil {
		return response{StatusCode: resp.StatusCode}, fmt.Errorf("forgejo scm: read %s: %w", req.URL.Path, err)
	}
	if len(body) > responseBodyMaxBytes {
		return response{StatusCode: resp.StatusCode}, fmt.Errorf("%w: %s", ErrResponseTooLarge, req.URL.Path)
	}
	return response{
		StatusCode: resp.StatusCode,
		ETag:       resp.Header.Get("ETag"),
		Body:       body,
		Link:       resp.Header.Get("Link"),
		TotalCount: totalCountHeader(resp.Header),
	}, nil
}

func totalCountHeader(h http.Header) int {
	n, err := strconv.Atoi(strings.TrimSpace(h.Get("X-Total-Count")))
	if err != nil || n < 0 {
		return -1
	}
	return n
}

func (c *Client) authorize(ctx context.Context, req *http.Request) error {
	if c.tokens == nil {
		return nil
	}
	tok, err := c.tokens.Token(ctx)
	if err != nil {
		return err
	}
	req.Header.Set("Authorization", "token "+tok)
	return nil
}

// webURL makes a link Forgejo reports relative to its web root (Forgejo
// Actions statuses carry target_url "/owner/repo/actions/runs/1/jobs/0")
// absolute. Absolute and empty links are returned unchanged.
func (c *Client) webURL(link string) string {
	link = strings.TrimSpace(link)
	if !strings.HasPrefix(link, "/") || strings.HasPrefix(link, "//") {
		return link
	}
	return c.apiBase.Scheme + "://" + c.apiBase.Host + link
}

func (c *Client) url(path string, q url.Values) string {
	u := c.apiBase.String() + path
	if len(q) > 0 {
		u += "?" + q.Encode()
	}
	return u
}

// resolvePageURL resolves a Link: rel="next" URL against the API base and
// rejects it unless it keeps the base's scheme, host and API path.
func (c *Client) resolvePageURL(link string) (string, error) {
	ref, err := url.Parse(link)
	if err != nil {
		return "", fmt.Errorf("%w: unparseable", ErrPaginationURLRejected)
	}
	u := c.apiBase.ResolveReference(ref)
	if !strings.EqualFold(u.Scheme, c.apiBase.Scheme) || !strings.EqualFold(u.Host, c.apiBase.Host) || u.User != nil {
		return "", fmt.Errorf("%w: %s://%s is not %s://%s", ErrPaginationURLRejected, u.Scheme, u.Host, c.apiBase.Scheme, c.apiBase.Host)
	}
	if u.Path != c.apiBase.Path && !strings.HasPrefix(u.Path, c.apiBase.Path+"/") {
		return "", fmt.Errorf("%w: path %q is outside %q", ErrPaginationURLRejected, u.Path, c.apiBase.Path)
	}
	return u.String(), nil
}

func (c *Client) storeCacheEntry(key, etag string, body []byte) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if _, ok := c.etags[key]; !ok {
		c.order = append(c.order, key)
	}
	c.etags[key] = etag
	c.bodies[key] = bytes.Clone(body)
	for len(c.order) > cacheMaxEntries {
		evict := c.order[0]
		c.order = c.order[1:]
		delete(c.etags, evict)
		delete(c.bodies, evict)
	}
}

// parseNextLink extracts the rel="next" URL from a Link header like
// <https://host/api/v1/...?page=2>; rel="next", <...>; rel="last".
func parseNextLink(header string) string {
	for _, part := range strings.Split(header, ",") {
		target, params, ok := strings.Cut(strings.TrimSpace(part), ";")
		if !ok || !strings.Contains(params, `rel="next"`) {
			continue
		}
		target = strings.TrimSpace(target)
		if strings.HasPrefix(target, "<") && strings.HasSuffix(target, ">") {
			return target[1 : len(target)-1]
		}
	}
	return ""
}

func classifyError(resp *http.Response, body []byte, now time.Time) error {
	msg := forgejoMessage(body)
	switch resp.StatusCode {
	case http.StatusNotFound:
		return ErrNotFound
	case http.StatusUnauthorized, http.StatusForbidden:
		if msg != "" {
			return fmt.Errorf("%w: %s", ErrAuthFailed, msg)
		}
		return ErrAuthFailed
	case http.StatusTooManyRequests:
		return &RateLimitError{RetryAfter: retryAfter(resp.Header.Get("Retry-After"), now), Message: msg}
	default:
		if msg == "" {
			msg = resp.Status
		}
		return fmt.Errorf("forgejo scm: %s", msg)
	}
}

// retryAfter parses Retry-After as seconds or an HTTP date.
func retryAfter(v string, now time.Time) time.Duration {
	v = strings.TrimSpace(v)
	if v == "" {
		return 0
	}
	if sec, err := strconv.Atoi(v); err == nil {
		if sec > 0 {
			return time.Duration(sec) * time.Second
		}
		return 0
	}
	if t, err := http.ParseTime(v); err == nil && t.After(now) {
		return t.Sub(now)
	}
	return 0
}

// forgejoMessage returns the "message" of a Forgejo error body, shortened to
// one line.
func forgejoMessage(body []byte) string {
	var v struct {
		Message string `json:"message"`
	}
	if json.Unmarshal(body, &v) != nil {
		return ""
	}
	msg := strings.Join(strings.Fields(v.Message), " ")
	if len(msg) > errorMessageMaxChars {
		msg = msg[:errorMessageMaxChars] + "..."
	}
	return msg
}

func firstNonEmpty(values ...string) string {
	for _, v := range values {
		if v != "" {
			return v
		}
	}
	return ""
}
