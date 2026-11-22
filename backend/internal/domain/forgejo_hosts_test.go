package domain

// forgejo: fork-only tests for Forgejo host detection.

import (
	"slices"
	"testing"
)

func TestParseForgejoHostEntry(t *testing.T) {
	for _, tc := range []struct {
		raw  string
		want ForgejoHost
	}{
		{"Codeberg.org", ForgejoHost{Hostname: "codeberg.org", Authority: "codeberg.org", Scheme: "https"}},
		{" git.example.com:3000/ ", ForgejoHost{Hostname: "git.example.com", Authority: "git.example.com:3000", Scheme: "https"}},
		{"https://git.example.com", ForgejoHost{Hostname: "git.example.com", Authority: "git.example.com", Scheme: "https"}},
		{"http://localhost:3000", ForgejoHost{Hostname: "localhost", Authority: "localhost:3000", Scheme: "http"}},
		{"http://127.0.0.1:3000", ForgejoHost{Hostname: "127.0.0.1", Authority: "127.0.0.1:3000", Scheme: "http"}},
		{"http://[::1]:3000", ForgejoHost{Hostname: "::1", Authority: "[::1]:3000", Scheme: "http"}},
	} {
		got, err := ParseForgejoHostEntry(tc.raw)
		if err != nil || got != tc.want {
			t.Errorf("ParseForgejoHostEntry(%q) = %+v, %v; want %+v", tc.raw, got, err, tc.want)
		}
	}
	for _, raw := range []string{
		"",
		"http://git.example.com", // plain http only for loopback hosts
		"http://localhost.example.com:3000",
		"ftp://git.example.com",
		"git.example.com/forgejo",
		"git.example.com:",
		"git.example.com:0",
		"git.example.com:99999",
		"user@git.example.com",
		"https://git.example.com?x=1",
	} {
		if got, err := ParseForgejoHostEntry(raw); err == nil {
			t.Errorf("ParseForgejoHostEntry(%q) = %+v, want error", raw, got)
		}
	}
}

func TestParseForgejoHostEntries(t *testing.T) {
	hosts, rejected := ParseForgejoHostEntries([]string{"git.example.com:3000", "http://git.example.com", "git.example.com:4000", "codeberg.org"})
	want := []ForgejoHost{
		{Hostname: "git.example.com", Authority: "git.example.com:3000", Scheme: "https"}, // first valid entry wins
		{Hostname: "codeberg.org", Authority: "codeberg.org", Scheme: "https"},
	}
	if !slices.Equal(hosts, want) || !slices.Equal(rejected, []string{"http://git.example.com"}) {
		t.Fatalf("ParseForgejoHostEntries = %+v, rejected %q", hosts, rejected)
	}
}

func TestForgejoHostname(t *testing.T) {
	for _, tc := range []struct{ in, want string }{
		{"Codeberg.org", "codeberg.org"},
		{" git.example.com:3000 ", "git.example.com"},
		{"https://git.example.com:3000/", "git.example.com"},
		{"http://localhost:3000", "localhost"},
		{"[::1]:3000", "::1"},
		{"", ""},
	} {
		if got := ForgejoHostname(tc.in); got != tc.want {
			t.Errorf("ForgejoHostname(%q) = %q, want %q", tc.in, got, tc.want)
		}
	}
}

func TestForgejoHostsFromEnv(t *testing.T) {
	t.Setenv(ForgejoHostsEnv, " Git.Example.com:3000 ,,http://localhost:3000/, codeberg.org")
	got := ForgejoHostsFromEnv()
	want := []string{"git.example.com:3000", "http://localhost:3000", "codeberg.org"}
	if !slices.Equal(got, want) {
		t.Fatalf("ForgejoHostsFromEnv() = %q, want %q", got, want)
	}
}

func TestIsForgejoHost(t *testing.T) {
	restore := SetForgejoHostsForTest([]string{"git.example.com:3000", "http://localhost:3000", "http://git.insecure.example", "codeberg.org"})
	defer restore()
	for _, tc := range []struct {
		host string
		want bool
	}{
		{"codeberg.org", true},
		{"CODEBERG.ORG", true},
		{"git.example.com", true},
		{"git.example.com:2222", true}, // SSH port differs from the configured web port
		{"localhost:3000", true},
		{"git.insecure.example", false}, // its http:// entry was rejected
		{"gitlab.com", false},
		{"github.com", false},
		{"evil-git.example.com", false},
		{"", false},
	} {
		if got := IsForgejoHost(tc.host); got != tc.want {
			t.Errorf("IsForgejoHost(%q) = %v, want %v", tc.host, got, tc.want)
		}
	}
}

func TestLookupForgejoHostReturnsConfiguredAuthority(t *testing.T) {
	restore := SetForgejoHostsForTest([]string{"git.example.com:3000", "http://localhost:3000"})
	defer restore()
	h, ok := LookupForgejoHost("git.example.com:2222")
	if !ok || h.BaseURL() != "https://git.example.com:3000" {
		t.Fatalf("LookupForgejoHost(ssh port) = %+v, %v", h, ok)
	}
	h, ok = LookupForgejoHost("localhost")
	if !ok || h.BaseURL() != "http://localhost:3000" {
		t.Fatalf("LookupForgejoHost(localhost) = %+v, %v", h, ok)
	}
}

func TestIsLoopbackHostname(t *testing.T) {
	for _, tc := range []struct {
		in   string
		want bool
	}{{"localhost", true}, {"LOCALHOST", true}, {"127.0.0.1", true}, {"::1", true}, {"[::1]", true}, {"127.0.0.2", false}, {"localhost.example.com", false}, {"", false}} {
		if got := IsLoopbackHostname(tc.in); got != tc.want {
			t.Errorf("IsLoopbackHostname(%q) = %v, want %v", tc.in, got, tc.want)
		}
	}
}

func TestCodebergIsAlwaysConfigured(t *testing.T) {
	t.Setenv(ForgejoHostsEnv, "")
	if !slices.Contains(ForgejoHostsFromEnv(), "codeberg.org") {
		t.Fatal("codeberg.org must always be configured")
	}
}
