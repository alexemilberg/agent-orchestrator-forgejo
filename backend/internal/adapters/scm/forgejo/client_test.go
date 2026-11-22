package forgejo

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strconv"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func newTestClient(t *testing.T, handler http.Handler, tokens TokenSource) *Client {
	t.Helper()
	srv := httptest.NewServer(handler)
	t.Cleanup(srv.Close)
	c, err := NewClient(ClientOptions{BaseURL: srv.URL, Token: tokens, HTTPClient: srv.Client()})
	if err != nil {
		t.Fatal(err)
	}
	return c
}

// countingServer is a server that must never be reached.
func countingServer(t *testing.T) (*httptest.Server, *atomic.Int32) {
	t.Helper()
	var hits atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		_, _ = w.Write([]byte(`[]`))
	}))
	t.Cleanup(srv.Close)
	return srv, &hits
}

func TestClientSendsTokenUserAgentAndAPIPath(t *testing.T) {
	c := newTestClient(t, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/api/v1/user" || r.Header.Get("Authorization") != "token secret" ||
			r.Header.Get("User-Agent") != defaultUserAgent || r.Header.Get("Accept") != "application/json" {
			t.Errorf("request %s auth=%q ua=%q accept=%q", r.URL.Path, r.Header.Get("Authorization"), r.Header.Get("User-Agent"), r.Header.Get("Accept"))
		}
		_, _ = w.Write([]byte(`{"login":"alice"}`))
	}), StaticTokenSource("secret"))
	resp, err := c.get(context.Background(), "/user", nil)
	if err != nil || string(resp.Body) != `{"login":"alice"}` {
		t.Fatalf("get = %q, %v", resp.Body, err)
	}
}

func TestClientWithoutTokensSendsNoAuthorization(t *testing.T) {
	c := newTestClient(t, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if got := r.Header.Get("Authorization"); got != "" {
			t.Errorf("Authorization = %q, want none", got)
		}
	}), nil)
	if _, err := c.get(context.Background(), "/version", nil); err != nil {
		t.Fatal(err)
	}
}

func TestClientTokenErrorSendsNoRequest(t *testing.T) {
	var hits atomic.Int32
	c := newTestClient(t, http.HandlerFunc(func(http.ResponseWriter, *http.Request) { hits.Add(1) }), StaticTokenSource(""))
	if _, err := c.get(context.Background(), "/user", nil); !errors.Is(err, ErrNoToken) {
		t.Fatalf("err = %v, want ErrNoToken", err)
	}
	if hits.Load() != 0 {
		t.Fatalf("server hit %d times, want 0", hits.Load())
	}
}

func TestClientETagCacheReplaysNotModified(t *testing.T) {
	var hits atomic.Int32
	c := newTestClient(t, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		n := hits.Add(1)
		if n > 1 && r.Header.Get("If-None-Match") != `"v1"` {
			t.Errorf("request %d If-None-Match = %q", n, r.Header.Get("If-None-Match"))
		}
		if r.Header.Get("If-None-Match") == `"v1"` {
			w.WriteHeader(http.StatusNotModified)
			return
		}
		w.Header().Set("ETag", `"v1"`)
		_, _ = w.Write([]byte(`{"n":1}`))
	}), nil)
	ctx := context.Background()
	first, err := c.get(ctx, "/repos/o/r", nil)
	if err != nil || first.NotModified {
		t.Fatalf("first = %+v, %v", first, err)
	}
	second, err := c.get(ctx, "/repos/o/r", nil)
	if err != nil || !second.NotModified || string(second.Body) != `{"n":1}` || second.ETag != `"v1"` {
		t.Fatalf("second = %+v, %v", second, err)
	}
}

func TestClient304WithoutCachedBodyIsAnError(t *testing.T) {
	c := newTestClient(t, http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusNotModified)
	}), nil)
	if _, err := c.get(context.Background(), "/repos/o/r", nil); err == nil {
		t.Fatal("304 without a cached body must fail")
	}
}

func TestClientCacheEvictsOldestEntry(t *testing.T) {
	c, err := NewClient(ClientOptions{BaseURL: "https://codeberg.org"})
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i <= cacheMaxEntries; i++ {
		c.storeCacheEntry(strconv.Itoa(i), "e", []byte("b"))
	}
	if _, ok := c.etags["0"]; ok || len(c.etags) != cacheMaxEntries {
		t.Fatalf("cache holds %d entries, oldest present=%v", len(c.etags), ok)
	}
}

func TestClientClassifiesErrors(t *testing.T) {
	now := time.Date(2026, 11, 22, 12, 0, 0, 0, time.UTC)
	for _, tc := range []struct {
		name     string
		status   int
		header   map[string]string
		body     string
		is       error
		contains string
		retry    time.Duration
	}{
		{name: "not found", status: 404, is: ErrNotFound},
		{name: "unauthorized", status: 401, body: `{"message":"token is required"}`, is: ErrAuthFailed, contains: "token is required"},
		{name: "forbidden", status: 403, is: ErrAuthFailed},
		{name: "rate limited seconds", status: 429, header: map[string]string{"Retry-After": "7"}, is: ErrRateLimited, retry: 7 * time.Second},
		{name: "rate limited date", status: 429, header: map[string]string{"Retry-After": now.Add(90 * time.Second).Format(http.TimeFormat)}, is: ErrRateLimited, retry: 90 * time.Second},
		{name: "server error message", status: 500, body: `{"message":"boom\n  again"}`, contains: "forgejo scm: boom again"},
		{name: "server error status", status: 502, contains: "502"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
				for k, v := range tc.header {
					w.Header().Set(k, v)
				}
				w.WriteHeader(tc.status)
				_, _ = w.Write([]byte(tc.body))
			}))
			defer srv.Close()
			c, err := NewClient(ClientOptions{BaseURL: srv.URL, Clock: func() time.Time { return now }})
			if err != nil {
				t.Fatal(err)
			}
			_, err = c.get(context.Background(), "/x", nil)
			if err == nil {
				t.Fatal("want error")
			}
			if tc.is != nil && !errors.Is(err, tc.is) {
				t.Errorf("err = %v, want %v", err, tc.is)
			}
			if tc.contains != "" && !strings.Contains(err.Error(), tc.contains) {
				t.Errorf("err = %q, want it to contain %q", err, tc.contains)
			}
			if tc.retry > 0 {
				var rl interface {
					GetRetryAfter() time.Duration
					GetResetAt() time.Time
				}
				if !errors.As(fmt.Errorf("wrapped: %w", err), &rl) || rl.GetRetryAfter() != tc.retry {
					t.Errorf("rate-limit hint = %v, want %v", rl, tc.retry)
				}
			}
		})
	}
}

func TestClientRejectsCrossOriginRedirect(t *testing.T) {
	other, otherHits := countingServer(t)
	c := newTestClient(t, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, other.URL+"/api/v1/user", http.StatusFound)
	}), StaticTokenSource("secret"))
	if _, err := c.get(context.Background(), "/user", nil); !errors.Is(err, ErrRedirectRejected) {
		t.Fatalf("err = %v, want ErrRedirectRejected", err)
	}
	if otherHits.Load() != 0 {
		t.Fatalf("redirect target was contacted %d times", otherHits.Load())
	}
}

func TestClientFollowsSameOriginRedirect(t *testing.T) {
	c := newTestClient(t, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/api/v1/repos/old/r" {
			http.Redirect(w, r, "/api/v1/repos/new/r", http.StatusMovedPermanently)
			return
		}
		if r.Header.Get("Authorization") != "token secret" {
			t.Errorf("redirected request lost its token")
		}
		_, _ = w.Write([]byte(`{"full_name":"new/r"}`))
	}), StaticTokenSource("secret"))
	resp, err := c.get(context.Background(), "/repos/old/r", nil)
	if err != nil || !strings.Contains(string(resp.Body), "new/r") {
		t.Fatalf("get = %q, %v", resp.Body, err)
	}
}

func TestNewClientRejectsBadBaseURL(t *testing.T) {
	for _, base := range []string{"", "codeberg.org", "ftp://codeberg.org", "https://user@codeberg.org"} {
		if _, err := NewClient(ClientOptions{BaseURL: base}); err == nil {
			t.Errorf("NewClient(%q) succeeded, want error", base)
		}
	}
}

// pagedServer serves page N of /api/v1/items with a next link built by next.
func pagedServer(t *testing.T, next func(srvURL string, page int) string) (*httptest.Server, *atomic.Int32) {
	t.Helper()
	var hits atomic.Int32
	var srv *httptest.Server
	srv = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		if r.Header.Get("Authorization") != "token secret" {
			t.Errorf("page request without token")
		}
		page, _ := strconv.Atoi(r.URL.Query().Get("page"))
		if page == 0 {
			page = 1
		}
		if link := next(srv.URL, page); link != "" {
			w.Header().Set("Link", link)
		}
		_, _ = fmt.Fprintf(w, "[%d]", page)
	}))
	t.Cleanup(srv.Close)
	return srv, &hits
}

func pagedClient(t *testing.T, srv *httptest.Server) *Client {
	t.Helper()
	c, err := NewClient(ClientOptions{BaseURL: srv.URL, Token: StaticTokenSource("secret"), HTTPClient: srv.Client()})
	if err != nil {
		t.Fatal(err)
	}
	return c
}

func collectPages(t *testing.T, c *Client, stopAfter int) ([]string, bool, error) {
	t.Helper()
	var pages []string
	truncated, err := c.getPages(context.Background(), "/items", nil, func(body []byte) (bool, error) {
		pages = append(pages, string(body))
		return stopAfter == 0 || len(pages) < stopAfter, nil
	})
	return pages, truncated, err
}

func TestGetPagesFollowsNextLinks(t *testing.T) {
	for name, next := range map[string]func(string, int) string{
		"absolute": func(u string, p int) string {
			if p >= 3 {
				return ""
			}
			return fmt.Sprintf(`<%s/api/v1/items?page=%d>; rel="next", <%s/api/v1/items?page=3>; rel="last"`, u, p+1, u)
		},
		"relative": func(_ string, p int) string {
			if p >= 3 {
				return ""
			}
			return fmt.Sprintf(`</api/v1/items?page=%d>; rel="next"`, p+1)
		},
	} {
		t.Run(name, func(t *testing.T) {
			srv, _ := pagedServer(t, next)
			pages, truncated, err := collectPages(t, pagedClient(t, srv), 0)
			if err != nil || truncated || strings.Join(pages, "") != "[1][2][3]" {
				t.Fatalf("pages = %q truncated=%v err=%v", pages, truncated, err)
			}
		})
	}
}

func TestGetPagesStopsWhenHandlerIsDone(t *testing.T) {
	srv, hits := pagedServer(t, func(u string, p int) string { return fmt.Sprintf(`<%s/api/v1/items?page=%d>; rel="next"`, u, p+1) })
	pages, truncated, err := collectPages(t, pagedClient(t, srv), 2)
	if err != nil || truncated || len(pages) != 2 || hits.Load() != 2 {
		t.Fatalf("pages = %q truncated=%v err=%v hits=%d", pages, truncated, err, hits.Load())
	}
}

func TestGetPagesCapsPageCount(t *testing.T) {
	srv, hits := pagedServer(t, func(u string, p int) string { return fmt.Sprintf(`<%s/api/v1/items?page=%d>; rel="next"`, u, p+1) })
	pages, truncated, err := collectPages(t, pagedClient(t, srv), 0)
	if err != nil || !truncated || len(pages) != maxPaginationPages || hits.Load() != maxPaginationPages {
		t.Fatalf("pages = %d truncated=%v err=%v hits=%d", len(pages), truncated, err, hits.Load())
	}
}

func TestGetPagesRejectsForeignNextLinks(t *testing.T) {
	other, otherHits := countingServer(t)
	for name, link := range map[string]func(srvURL string) string{
		"other host":  func(string) string { return other.URL + "/api/v1/items?page=2" },
		"scheme":      func(u string) string { return strings.Replace(u, "http://", "https://", 1) + "/api/v1/items?page=2" },
		"outside api": func(u string) string { return u + "/user/settings?page=2" },
		"credentials": func(u string) string {
			return strings.Replace(u, "http://", "http://user@", 1) + "/api/v1/items?page=2"
		},
	} {
		t.Run(name, func(t *testing.T) {
			srv, hits := pagedServer(t, func(u string, p int) string {
				if p > 1 {
					t.Errorf("rejected link was followed")
				}
				return "<" + link(u) + `>; rel="next"`
			})
			_, _, err := collectPages(t, pagedClient(t, srv), 0)
			if !errors.Is(err, ErrPaginationURLRejected) || hits.Load() != 1 {
				t.Fatalf("err = %v hits=%d, want ErrPaginationURLRejected after one page", err, hits.Load())
			}
		})
	}
	if otherHits.Load() != 0 {
		t.Fatalf("other host was contacted %d times", otherHits.Load())
	}
}

func TestParseNextLink(t *testing.T) {
	for _, tc := range []struct{ header, want string }{
		{`<https://h/api/v1/x?page=2>; rel="next", <https://h/api/v1/x?page=5>; rel="last"`, "https://h/api/v1/x?page=2"},
		{`<https://h/api/v1/x?page=5>; rel="last",<https://h/api/v1/x?page=3>;rel="next"`, "https://h/api/v1/x?page=3"},
		{`<https://h/api/v1/x?page=1>; rel="prev"`, ""},
		{``, ""},
		{`garbage`, ""},
	} {
		if got := parseNextLink(tc.header); got != tc.want {
			t.Errorf("parseNextLink(%q) = %q, want %q", tc.header, got, tc.want)
		}
	}
}
