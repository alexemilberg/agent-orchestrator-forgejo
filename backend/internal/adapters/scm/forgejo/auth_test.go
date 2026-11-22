package forgejo

import (
	"context"
	"errors"
	"maps"
	"strings"
	"testing"
)

func clearTokenEnv(t *testing.T) {
	t.Helper()
	for _, name := range append([]string{HostTokensEnv}, DefaultTokenEnvVars...) {
		t.Setenv(name, "")
	}
}

func TestEnvTokenSourceOrder(t *testing.T) {
	clearTokenEnv(t)
	ctx := context.Background()
	if _, err := (EnvTokenSource{}).Token(ctx); !errors.Is(err, ErrNoToken) {
		t.Fatalf("no env: err = %v, want ErrNoToken", err)
	}
	t.Setenv("GITEA_TOKEN", "gitea")
	t.Setenv("FORGEJO_TOKEN", " forgejo ")
	if got, _ := (EnvTokenSource{}).Token(ctx); got != "forgejo" {
		t.Fatalf("token = %q, want FORGEJO_TOKEN before GITEA_TOKEN", got)
	}
	t.Setenv("AO_FORGEJO_TOKEN", "ao")
	if got, _ := (EnvTokenSource{}).Token(ctx); got != "ao" {
		t.Fatalf("token = %q, want AO_FORGEJO_TOKEN first", got)
	}
	if got, _ := (EnvTokenSource{EnvVars: []string{"GITEA_TOKEN"}}).Token(ctx); got != "gitea" {
		t.Fatalf("custom vars token = %q, want gitea", got)
	}
}

func TestStaticTokenSource(t *testing.T) {
	if got, err := StaticTokenSource(" t ").Token(context.Background()); err != nil || got != "t" {
		t.Fatalf("Token = %q, %v", got, err)
	}
	if _, err := StaticTokenSource("  ").Token(context.Background()); !errors.Is(err, ErrNoToken) {
		t.Fatalf("empty token err = %v, want ErrNoToken", err)
	}
}

func TestParseHostTokens(t *testing.T) {
	got, err := ParseHostTokens(" git.example.com:3000 = abc ,, https://Codeberg.org=def")
	want := map[string]string{"git.example.com": "abc", "codeberg.org": "def"}
	if err != nil || !maps.Equal(got, want) {
		t.Fatalf("ParseHostTokens = %v, %v; want %v", got, err, want)
	}
	if got, err := ParseHostTokens(""); err != nil || len(got) != 0 {
		t.Fatalf("empty = %v, %v", got, err)
	}
	for _, raw := range []string{
		"s3cr3t",
		"=s3cr3t",
		"git.example.com=",
		"git.example.com=s3cr3t=x",
		"git.example.com=s3cr3t,git.example.com:3000=s3cr3t",
	} {
		_, err := ParseHostTokens(raw)
		if err == nil {
			t.Errorf("ParseHostTokens(%q) succeeded, want error", raw)
			continue
		}
		if strings.Contains(err.Error(), "s3cr3t") {
			t.Errorf("ParseHostTokens(%q) error leaks the token: %v", raw, err)
		}
	}
}
