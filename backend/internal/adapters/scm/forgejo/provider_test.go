package forgejo

import (
	"context"
	"errors"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"sync/atomic"
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

func mustHosts(t *testing.T, entries ...string) []domain.ForgejoHost {
	t.Helper()
	hosts, rejected := domain.ParseForgejoHostEntries(entries)
	if len(rejected) > 0 {
		t.Fatalf("invalid test host entries %q", rejected)
	}
	return hosts
}

// loopbackProvider serves handler on a plain-http loopback test server and
// returns a provider whose only host is that server.
func loopbackProvider(t *testing.T, handler http.Handler, opts ProviderOptions) (*Provider, string) {
	t.Helper()
	srv := httptest.NewServer(handler)
	t.Cleanup(srv.Close)
	authority := strings.TrimPrefix(srv.URL, "http://")
	opts.Hosts = mustHosts(t, srv.URL)
	opts.HTTPClient = srv.Client()
	return NewProvider(opts), authority
}

func TestParseRepository(t *testing.T) {
	p := NewProvider(ProviderOptions{Hosts: mustHosts(t, "codeberg.org", "git.example.com:3000", "http://localhost:3000")})
	repo := func(host, owner, name string) ports.SCMRepo {
		return ports.SCMRepo{Provider: domain.ForgejoProvider, Host: host, Owner: owner, Name: name, Repo: owner + "/" + name}
	}
	for _, tc := range []struct {
		remote string
		want   ports.SCMRepo
	}{
		{"https://codeberg.org/Owner/Repo.git", repo("codeberg.org", "Owner", "Repo")},
		{"https://Codeberg.org/owner/repo/", repo("codeberg.org", "owner", "repo")},
		{"git@codeberg.org:owner/repo.git", repo("codeberg.org", "owner", "repo")},
		{"https://user:secret@codeberg.org/owner/repo", repo("codeberg.org", "owner", "repo")},
		{"git://codeberg.org/owner/repo.git", repo("codeberg.org", "owner", "repo")},
		{"forgejo@git.example.com:team/app.git", repo("git.example.com:3000", "team", "app")},
		{"ssh://git@git.example.com:2222/team/app.git", repo("git.example.com:3000", "team", "app")}, // SSH port maps to the web authority
		{"https://git.example.com:3000/team/app", repo("git.example.com:3000", "team", "app")},
		{"http://localhost:3000/alice/app.git", repo("localhost:3000", "alice", "app")},
	} {
		got, ok := p.ParseRepository(tc.remote)
		if !ok || got != tc.want {
			t.Errorf("ParseRepository(%q) = %+v, %v; want %+v", tc.remote, got, ok, tc.want)
		}
	}
	for _, remote := range []string{
		"",
		"https://gitlab.com/owner/repo",
		"https://github.com/owner/repo",
		"git@unlisted.example:owner/repo.git",
		"https://codeberg.org/group/sub/repo", // no nested namespaces on Forgejo
		"https://codeberg.org/owner",
		"https://codeberg.org/owner/..",
		"file:///c/repos/app",
		`C:\repos\app`,
		"ftp://codeberg.org/owner/repo",
	} {
		if got, ok := p.ParseRepository(remote); ok {
			t.Errorf("ParseRepository(%q) = %+v, want no match", remote, got)
		}
	}
}

func TestNewProviderDropsPlainHTTPForNonLoopbackHost(t *testing.T) {
	p := NewProvider(ProviderOptions{Hosts: []domain.ForgejoHost{{Hostname: "git.example.com", Authority: "git.example.com", Scheme: "http"}}})
	if _, ok := p.ParseRepository("https://git.example.com/o/r"); ok {
		t.Fatal("an http host that is not loopback must not be trusted")
	}
	if _, err := p.clientFor("git.example.com"); !errors.Is(err, ErrHostNotAllowed) {
		t.Fatalf("clientFor err = %v, want ErrHostNotAllowed", err)
	}
}

func TestUnlistedHostGetsNoRequest(t *testing.T) {
	var hits atomic.Int32
	p, _ := loopbackProvider(t, http.HandlerFunc(func(http.ResponseWriter, *http.Request) { hits.Add(1) }), ProviderOptions{Token: StaticTokenSource("secret")})
	if _, err := p.clientFor("evil.example"); !errors.Is(err, ErrHostNotAllowed) {
		t.Fatalf("clientFor err = %v, want ErrHostNotAllowed", err)
	}
	if _, err := p.AuthenticatedIdentityForHost(context.Background(), "evil.example"); !errors.Is(err, ErrHostNotAllowed) {
		t.Fatalf("identity err = %v, want ErrHostNotAllowed", err)
	}
	if hits.Load() != 0 {
		t.Fatalf("server hit %d times, want 0", hits.Load())
	}
}

func TestAuthenticatedIdentityForHostIsCachedPerHost(t *testing.T) {
	var hits atomic.Int32
	p, authority := loopbackProvider(t, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		if r.URL.Path != "/api/v1/user" {
			t.Errorf("path = %q", r.URL.Path)
		}
		_, _ = w.Write([]byte(`{"login":"alice","id":7}`))
	}), ProviderOptions{Token: StaticTokenSource("secret")})
	ctx := context.Background()
	for _, host := range []string{authority, "127.0.0.1:2222", "127.0.0.1"} { // same hostname, any port
		ident, err := p.AuthenticatedIdentityForHost(ctx, host)
		if err != nil || ident != (ports.SCMIdentity{Login: "alice", Human: true}) {
			t.Fatalf("identity(%q) = %+v, %v", host, ident, err)
		}
	}
	if hits.Load() != 1 {
		t.Fatalf("GET /user called %d times, want 1", hits.Load())
	}
}

func TestAuthenticatedIdentityForHostMarksBots(t *testing.T) {
	p, authority := loopbackProvider(t, http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		_, _ = w.Write([]byte(`{"login":"renovate[bot]"}`))
	}), ProviderOptions{Token: StaticTokenSource("secret")})
	ident, err := p.AuthenticatedIdentityForHost(context.Background(), authority)
	if err != nil || ident.Human || ident.Authored("renovate[bot]") {
		t.Fatalf("identity = %+v, %v; want a non-human account", ident, err)
	}
}

func TestAuthenticatedIdentityForHostErrors(t *testing.T) {
	for name, handler := range map[string]http.HandlerFunc{
		"empty login":  func(w http.ResponseWriter, _ *http.Request) { _, _ = w.Write([]byte(`{"login":" "}`)) },
		"bad json":     func(w http.ResponseWriter, _ *http.Request) { _, _ = w.Write([]byte(`<html>`)) },
		"unauthorized": func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(http.StatusUnauthorized) },
	} {
		t.Run(name, func(t *testing.T) {
			p, authority := loopbackProvider(t, handler, ProviderOptions{Token: StaticTokenSource("secret")})
			if _, err := p.AuthenticatedIdentityForHost(context.Background(), authority); err == nil {
				t.Fatal("want error")
			}
			if len(p.identities) != 0 {
				t.Fatal("a failed lookup must not be cached")
			}
		})
	}
}

func TestPerHostTokensOverrideTheDefault(t *testing.T) {
	var mu sync.Mutex
	seen := map[string]string{}
	srv := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		host, _, _ := net.SplitHostPort(r.Host)
		mu.Lock()
		seen[host] = r.Header.Get("Authorization")
		mu.Unlock()
		_, _ = w.Write([]byte(`{"login":"user-at-` + host + `"}`))
	}))
	defer srv.Close()
	// Route every hostname to the test server; its certificate covers
	// example.com and 127.0.0.1, so both stay https.
	transport := srv.Client().Transport.(*http.Transport).Clone()
	addr := srv.Listener.Addr().String()
	transport.DialContext = func(ctx context.Context, network, _ string) (net.Conn, error) {
		var d net.Dialer
		return d.DialContext(ctx, network, addr)
	}
	_, port, _ := net.SplitHostPort(addr)
	p := NewProvider(ProviderOptions{
		Hosts:      mustHosts(t, "example.com:"+port, "127.0.0.1:"+port),
		Token:      StaticTokenSource("default-token"),
		HostTokens: map[string]TokenSource{"https://Example.com:" + port: StaticTokenSource("host-token")},
		HTTPClient: &http.Client{Transport: transport},
	})
	ctx := context.Background()
	for _, host := range []string{"example.com", "127.0.0.1"} {
		if _, err := p.AuthenticatedIdentityForHost(ctx, host); err != nil {
			t.Fatalf("identity(%s): %v", host, err)
		}
	}
	if seen["example.com"] != "token host-token" || seen["127.0.0.1"] != "token default-token" {
		t.Fatalf("tokens by host = %v", seen)
	}
}

type errTokenSource struct{ err error }

func (s errTokenSource) Token(context.Context) (string, error) { return "", s.err }

func TestSCMCredentialsAvailable(t *testing.T) {
	ctx := context.Background()
	hosts := mustHosts(t, "codeberg.org")
	for _, tc := range []struct {
		name    string
		opts    ProviderOptions
		want    bool
		wantErr bool
	}{
		{name: "none", opts: ProviderOptions{Hosts: hosts}},
		{name: "empty default", opts: ProviderOptions{Hosts: hosts, Token: StaticTokenSource("")}},
		{name: "default", opts: ProviderOptions{Hosts: hosts, Token: StaticTokenSource("t")}, want: true},
		{name: "host token only", opts: ProviderOptions{Hosts: hosts, Token: StaticTokenSource(""), HostTokens: map[string]TokenSource{"codeberg.org": StaticTokenSource("t")}}, want: true},
		{name: "broken source", opts: ProviderOptions{Hosts: hosts, Token: errTokenSource{errors.New("keyring locked")}}, wantErr: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			got, err := NewProvider(tc.opts).SCMCredentialsAvailable(ctx)
			if got != tc.want || (err != nil) != tc.wantErr {
				t.Fatalf("SCMCredentialsAvailable = %v, %v", got, err)
			}
		})
	}
}

func TestNewProviderFromEnv(t *testing.T) {
	t.Run("no token", func(t *testing.T) {
		clearTokenEnv(t)
		t.Setenv(domain.ForgejoHostsEnv, "git.example.com:3000")
		if _, err := NewProviderFromEnv(nil); !errors.Is(err, ErrNoToken) {
			t.Fatalf("err = %v, want ErrNoToken", err)
		}
	})
	t.Run("token for an unlisted host is ignored", func(t *testing.T) {
		clearTokenEnv(t)
		t.Setenv(domain.ForgejoHostsEnv, "")
		t.Setenv(HostTokensEnv, "other.example=abc")
		if _, err := NewProviderFromEnv(nil); !errors.Is(err, ErrNoToken) {
			t.Fatalf("err = %v, want ErrNoToken", err)
		}
	})
	t.Run("malformed host tokens", func(t *testing.T) {
		clearTokenEnv(t)
		t.Setenv("AO_FORGEJO_TOKEN", "t")
		t.Setenv(HostTokensEnv, "codeberg.org")
		if _, err := NewProviderFromEnv(nil); err == nil {
			t.Fatal("want error")
		}
	})
	t.Run("configured", func(t *testing.T) {
		clearTokenEnv(t)
		t.Setenv("AO_FORGEJO_TOKEN", "t")
		t.Setenv(domain.ForgejoHostsEnv, "git.example.com:3000, http://git.insecure.example")
		p, err := NewProviderFromEnv(nil)
		if err != nil {
			t.Fatal(err)
		}
		for remote, want := range map[string]bool{
			"git@codeberg.org:o/r.git":           true,
			"ssh://git@git.example.com:2222/o/r": true,
			"https://git.insecure.example/o/r":   false, // rejected http entry
			"https://gitlab.example.com/group/r": false,
		} {
			if _, ok := p.ParseRepository(remote); ok != want {
				t.Errorf("ParseRepository(%q) ok = %v, want %v", remote, ok, want)
			}
		}
	})
}

func TestIsBotLogin(t *testing.T) {
	for login, want := range map[string]bool{
		"renovate[bot]":   true,
		"ci-bot":          true,
		"Renovate":        true,
		"forgejo-actions": true,
		"gitea-actions":   true,
		"ghost":           true,
		"alice":           false,
		"robotics":        false,
		"":                false,
	} {
		if got := isBotLogin(login); got != want {
			t.Errorf("isBotLogin(%q) = %v, want %v", login, got, want)
		}
	}
}
