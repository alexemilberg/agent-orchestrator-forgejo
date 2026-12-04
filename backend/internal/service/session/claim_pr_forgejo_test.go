package session

// forgejo: fork-only tests for claiming Forgejo PR URLs.

import (
	"context"
	"errors"
	"strings"
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
)

func TestScmRepoForClaimForgejo(t *testing.T) {
	restore := domain.SetForgejoHostsForTest([]string{"codeberg.org", "git.example.com:3000", "http://localhost:3000", "https://127.0.0.1:3443"})
	defer restore()
	for _, tc := range []struct {
		url  string
		want ports.SCMRepo
	}{
		{"https://codeberg.org/Owner/Repo/pulls/12", ports.SCMRepo{Provider: domain.ForgejoProvider, Host: "codeberg.org", Owner: "Owner", Name: "Repo", Repo: "Owner/Repo"}},
		{"https://git.example.com:3000/team/app/pulls/3", ports.SCMRepo{Provider: domain.ForgejoProvider, Host: "git.example.com:3000", Owner: "team", Name: "app", Repo: "team/app"}},
		{"http://localhost:3000/alice/app/pulls/4", ports.SCMRepo{Provider: domain.ForgejoProvider, Host: "localhost:3000", Owner: "alice", Name: "app", Repo: "alice/app"}},
	} {
		got, err := scmRepoForClaim(tc.url)
		if err != nil || got != tc.want {
			t.Errorf("scmRepoForClaim(%q) = %+v, %v; want %+v", tc.url, got, err, tc.want)
		}
		if _, _, _, n, err := parsePRURL(tc.url); err != nil || n <= 0 {
			t.Errorf("parsePRURL(%q) number = %d, %v", tc.url, n, err)
		}
	}
	for _, raw := range []string{
		"https://codeberg.org/o/r/pulls/0",
		"https://codeberg.org/o/r/pulls/x",
		"https://codeberg.org/g/s/r/pulls/1",
		"https://codeberg.org/o/r/pull/1",
		"http://codeberg.org/o/r/pulls/1",
		"http://127.0.0.1:3443/o/r/pulls/1", // loopback, but configured for https
		"http://localhost:3000/o/r/-/merge_requests/1",
		"https://git.unlisted.example/o/r/pulls/1",
	} {
		if _, err := scmRepoForClaim(raw); err == nil {
			t.Errorf("scmRepoForClaim(%q) succeeded, want error", raw)
		}
	}
}

// TestClaimPRForgejo runs the whole claim path (normalizePRRef,
// requireProjectPRRepository, scmRepoForClaim) for Forgejo refs, issue #12.
func TestClaimPRForgejo(t *testing.T) {
	restore := domain.SetForgejoHostsForTest([]string{"codeberg.org", "git.example.com", "192.0.2.10", "forge.internal:3000", "http://localhost:3000"})
	defer restore()
	for _, tc := range []struct {
		name, origin, ref, wantURL, wantHost, wantRepo string
		wantErr                                        error
	}{
		{"URL, https origin", "https://git.example.com/o/r.git", "https://git.example.com/o/r/pulls/1", "https://git.example.com/o/r/pulls/1", "git.example.com", "o/r", nil},
		{"URL, SSH origin on another port", "ssh://git@git.example.com:2222/o/r.git", "https://git.example.com/o/r/pulls/1", "https://git.example.com/o/r/pulls/1", "git.example.com", "o/r", nil},
		{"number, SSH origin uses the web authority", "ssh://git@git.example.com:2222/o/r.git", "1", "https://git.example.com/o/r/pulls/1", "git.example.com", "o/r", nil},
		{"number, https origin", "https://git.example.com/o/r.git", "#1", "https://git.example.com/o/r/pulls/1", "git.example.com", "o/r", nil},
		{"number, configured web port", "ssh://git@forge.internal:2222/team/app.git", "7", "https://forge.internal:3000/team/app/pulls/7", "forge.internal:3000", "team/app", nil},
		{"URL, configured web port", "ssh://git@forge.internal:2222/team/app.git", "https://forge.internal:3000/team/app/pulls/7", "https://forge.internal:3000/team/app/pulls/7", "forge.internal:3000", "team/app", nil},
		{"URL port normalized to configured authority", "ssh://git@git.example.com:2222/o/r.git", "https://git.example.com:2222/o/r/pulls/1", "https://git.example.com/o/r/pulls/1", "git.example.com", "o/r", nil},
		{"number, IP origin", "ssh://git@192.0.2.10:2222/o/r.git", "1", "https://192.0.2.10/o/r/pulls/1", "192.0.2.10", "o/r", nil},
		{"loopback http", "http://localhost:3000/alice/app.git", "http://localhost:3000/alice/app/pulls/4", "http://localhost:3000/alice/app/pulls/4", "localhost:3000", "alice/app", nil},
		{"loopback http number", "ssh://git@localhost:2222/alice/app.git", "4", "http://localhost:3000/alice/app/pulls/4", "localhost:3000", "alice/app", nil},
		{"codeberg number", "git@codeberg.org:Owner/Repo.git", "12", "https://codeberg.org/Owner/Repo/pulls/12", "codeberg.org", "Owner/Repo", nil},
		// Two listed hosts are two instances until AO can alias them.
		{"other listed instance", "ssh://git@192.0.2.10:2222/o/r.git", "https://git.example.com/o/r/pulls/1", "", "", "", ErrProjectMismatch},
		{"other repository", "ssh://git@git.example.com:2222/o/r.git", "https://git.example.com/o/other/pulls/1", "", "", "", ErrProjectMismatch},
		{"listed vs unlisted host", "ssh://git@git.unlisted.example:2222/o/r.git", "https://git.example.com/o/r/pulls/1", "", "", "", ErrProjectMismatch},
		{"GitLab route on a Forgejo host", "https://git.example.com/o/r.git", "https://git.example.com/o/r/-/merge_requests/1", "", "", "", ErrInvalidPRRef},
		{"pulls route on an unlisted host", "https://git.unlisted.example/o/r.git", "https://git.unlisted.example/o/r/pulls/1", "", "", "", ErrInvalidPRRef},
	} {
		t.Run(tc.name, func(t *testing.T) {
			st := newFakeStore()
			st.sessions["demo-1"] = domain.SessionRecord{ID: "demo-1", ProjectID: "demo", Kind: domain.KindWorker, Metadata: domain.SessionMetadata{WorkspacePath: "/ws"}}
			st.projects["demo"] = domain.ProjectRecord{ID: "demo", RepoOriginURL: tc.origin}
			scm := &claimTargetSCM{}
			claimer := &fakePRClaimer{}
			svc := NewWithDeps(Deps{Store: st, SCM: scm, PRClaimer: claimer})
			_, err := svc.ClaimPR(context.Background(), "demo-1", tc.ref, ClaimPROptions{})
			if !errors.Is(err, tc.wantErr) {
				t.Fatalf("error = %v, want %v", err, tc.wantErr)
			}
			if tc.wantErr != nil {
				if len(scm.refs) != 0 || claimer.called {
					t.Fatal("rejected claim reached SCM or storage")
				}
				return
			}
			want := ports.SCMRepo{Provider: domain.ForgejoProvider, Host: tc.wantHost, Owner: strings.Split(tc.wantRepo, "/")[0], Name: strings.Split(tc.wantRepo, "/")[1], Repo: tc.wantRepo}
			if len(scm.refs) != 1 || scm.refs[0].Repo != want || scm.refs[0].URL != tc.wantURL {
				t.Fatalf("SCM target = %+v, want repo %+v url %s", scm.refs, want, tc.wantURL)
			}
			if !claimer.called || claimer.gotPR.URL != tc.wantURL || claimer.gotPR.Repo != tc.wantRepo {
				t.Fatalf("persisted claim = %+v", claimer.gotPR)
			}
		})
	}
}
