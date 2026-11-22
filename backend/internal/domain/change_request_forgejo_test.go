package domain

// forgejo: fork-only tests for Forgejo repository and PR URL parsing.

import "testing"

func TestRepositoryProviderForgejo(t *testing.T) {
	restore := SetForgejoHostsForTest([]string{"codeberg.org", "git.example.com:3000"})
	defer restore()
	for _, tc := range []struct{ host, want string }{
		{"codeberg.org", ForgejoProvider},
		{"Codeberg.org:443", ForgejoProvider},
		{"git.example.com:2222", ForgejoProvider},
		{"github.com", "github"},
		{"gitlab.com", "gitlab"},
		{"gitlab.example.com", "gitlab"}, // unlisted self-hosted hosts keep the GitLab fallback
	} {
		if got := RepositoryProvider(tc.host); got != tc.want {
			t.Errorf("RepositoryProvider(%q) = %q, want %q", tc.host, got, tc.want)
		}
	}
}

func TestParseRepositoryIdentityForgejo(t *testing.T) {
	restore := SetForgejoHostsForTest([]string{"codeberg.org", "git.example.com:3000"})
	defer restore()
	valid := []struct {
		raw  string
		want RepositoryIdentity
	}{
		{"https://codeberg.org/Owner/Repo.git", RepositoryIdentity{Provider: ForgejoProvider, Host: "codeberg.org", Namespace: "Owner", Name: "Repo"}},
		{"git@codeberg.org:owner/repo.git", RepositoryIdentity{Provider: ForgejoProvider, Host: "codeberg.org", Namespace: "owner", Name: "repo"}},
		{"ssh://git@git.example.com:2222/team/app.git", RepositoryIdentity{Provider: ForgejoProvider, Host: "git.example.com:2222", Namespace: "team", Name: "app"}},
	}
	for _, tc := range valid {
		got, err := ParseRepositoryIdentity(tc.raw)
		if err != nil || got != tc.want {
			t.Errorf("ParseRepositoryIdentity(%q) = %+v, %v; want %+v", tc.raw, got, err, tc.want)
		}
	}
	for _, raw := range []string{
		"https://codeberg.org/group/sub/repo", // Forgejo has no nested namespaces
		"https://codeberg.org/owner/repo/pulls/7",
		"https://codeberg.org/owner",
	} {
		if got, err := ParseRepositoryIdentity(raw); err == nil {
			t.Errorf("ParseRepositoryIdentity(%q) = %+v, want error", raw, got)
		}
	}
}

func TestParseChangeRequestURLForgejo(t *testing.T) {
	restore := SetForgejoHostsForTest([]string{"codeberg.org", "localhost:3000"})
	defer restore()
	for _, tc := range []struct{ input, url, key string }{
		{"https://codeberg.org/Owner/Repo/pulls/042/", "https://codeberg.org/Owner/Repo/pulls/42", "forgejo|codeberg.org|Owner/Repo|42"},
		{"http://localhost:3000/alice/app/pulls/3", "http://localhost:3000/alice/app/pulls/3", "forgejo|localhost:3000|alice/app|3"},
	} {
		got, err := ParseChangeRequestURL(tc.input)
		if err != nil || got.URL != tc.url || got.Key() != tc.key || got.Provider != ForgejoProvider {
			t.Errorf("ParseChangeRequestURL(%q) = %+v, %v; want url %q key %q", tc.input, got, err, tc.url, tc.key)
		}
	}
	for _, input := range []string{
		"https://codeberg.org/o/r/pulls/0",
		"https://codeberg.org/o/r/pulls/x",
		"https://codeberg.org/o/r/pull/1",
		"https://codeberg.org/o/r/issues/1",
		"https://codeberg.org/g/s/r/pulls/1",
		"https://codeberg.org/o/r/-/merge_requests/1",
		"https://codeberg.org/o/r/pulls/1?x=1",
		"https://git.unlisted.example/o/r/pulls/1", // unlisted host is GitLab, and GitLab has no /pulls/
	} {
		if got, err := ParseChangeRequestURL(input); err == nil {
			t.Errorf("ParseChangeRequestURL(%q) = %+v, want error", input, got)
		}
	}
}

func TestCanonicalRepositoryValidationForgejo(t *testing.T) {
	restore := SetForgejoHostsForTest([]string{"codeberg.org"})
	defer restore()
	for _, tc := range []struct {
		name, origin, canonical string
		valid                   bool
	}{
		{"forgejo fork", "git@codeberg.org:alice/repo.git", "https://codeberg.org/acme/repo", true},
		{"cross provider", "https://codeberg.org/alice/repo", "https://gitlab.com/acme/repo", false},
		{"PR URL", "https://codeberg.org/alice/repo", "https://codeberg.org/acme/repo/pulls/7", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			cfg := ProjectConfig{CanonicalRepoURL: tc.canonical}
			if err := cfg.ValidateCanonicalRepository(tc.origin); (err == nil) != tc.valid {
				t.Fatalf("validation = %v, valid=%v", err, tc.valid)
			}
		})
	}
}
