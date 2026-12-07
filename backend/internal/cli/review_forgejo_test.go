package cli

// forgejo: fork-only tests for `ao review post-forgejo` and `view-forgejo`.

import (
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/domain"
)

const forgejoReviewHead = "42c4fa450ebbfec3e978781fc1fe0509d62bca64"

// fakeForgejoReviews is a loopback Forgejo with one PR, owner/app#7.
type fakeForgejoReviews struct {
	mu       sync.Mutex
	requests []*http.Request
	bodies   []map[string]any
}

func (f *fakeForgejoReviews) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	raw, _ := io.ReadAll(r.Body)
	var body map[string]any
	_ = json.Unmarshal(raw, &body)
	f.mu.Lock()
	f.requests = append(f.requests, r)
	f.bodies = append(f.bodies, body)
	f.mu.Unlock()
	w.Header().Set("Content-Type", "application/json")
	base := "http://" + r.Host
	switch {
	case r.Method == http.MethodGet && r.URL.Path == "/api/v1/user":
		_, _ = io.WriteString(w, `{"login":"aoadmin"}`)
	case r.Method == http.MethodPost && r.URL.Path == "/api/v1/repos/owner/app/pulls/7/reviews":
		_, _ = io.WriteString(w, `{"id": 55, "html_url": "`+base+`/owner/app/pulls/7#issuecomment-9"}`)
	case r.Method == http.MethodGet && r.URL.Path == "/api/v1/repos/owner/app/pulls/7":
		_, _ = io.WriteString(w, `{"number": 7, "title": "Add feature", "state": "open", "html_url": "`+base+`/owner/app/pulls/7",
			"user": {"login": "alice"}, "body": "why",
			"base": {"ref": "main", "sha": "basesha"}, "head": {"ref": "feat", "sha": "`+forgejoReviewHead+`"}, "merge_base": "mergebase"}`)
	default:
		http.NotFound(w, r)
	}
}

func (f *fakeForgejoReviews) posts() []map[string]any {
	f.mu.Lock()
	defer f.mu.Unlock()
	var out []map[string]any
	for i, r := range f.requests {
		if r.Method == http.MethodPost {
			out = append(out, f.bodies[i])
		}
	}
	return out
}

// listForgejo starts the fake instance and lists it the way the daemon's
// environment does; the reviewer process inherits that environment.
func listForgejo(t *testing.T, token string) (*fakeForgejoReviews, string) {
	t.Helper()
	fake := &fakeForgejoReviews{}
	srv := httptest.NewServer(fake)
	t.Cleanup(srv.Close)
	t.Setenv(domain.ForgejoHostsEnv, srv.URL)
	t.Setenv("AO_FORGEJO_TOKEN", token)
	t.Setenv("AO_FORGEJO_HOST_TOKENS", "")
	t.Setenv("FORGEJO_TOKEN", "")
	t.Setenv("GITEA_TOKEN", "")
	t.Cleanup(domain.SetForgejoHostsForTest([]string{srv.URL}))
	return fake, srv.URL
}

func TestReviewPostForgejoPostsTheReview(t *testing.T) {
	fake, base := listForgejo(t, "tok")
	input := `{"pr":"` + base + `/owner/app/pulls/7","review":{"event":"COMMENT","commit_id":"` + forgejoReviewHead + `","body":"summary",` +
		`"comments":[{"path":"main.go","line":2,"side":"RIGHT","body":"[P1] fix"},{"path":"old.go","line":5,"side":"LEFT","body":"[P2] gone"}]}}`
	out, _, err := executeCLI(t, Deps{In: strings.NewReader(input)}, "review", "post-forgejo")
	if err != nil || out != "55\n" {
		t.Fatalf("post-forgejo = %q, %v; want the review id", out, err)
	}
	posts := fake.posts()
	if len(posts) != 1 {
		t.Fatalf("posts = %+v", posts)
	}
	if posts[0]["event"] != "COMMENT" || posts[0]["commit_id"] != forgejoReviewHead || posts[0]["body"] != "summary" {
		t.Errorf("review = %+v", posts[0])
	}
	comments, _ := posts[0]["comments"].([]any)
	if len(comments) != 2 {
		t.Fatalf("comments = %+v", comments)
	}
	first, _ := comments[0].(map[string]any)
	second, _ := comments[1].(map[string]any)
	if first["new_position"] != float64(2) || second["old_position"] != float64(5) || second["new_position"] != float64(0) {
		t.Errorf("comments = %+v", comments)
	}
	for _, r := range fake.requests {
		if r.Method == http.MethodPost && r.Header.Get("Authorization") != "token tok" {
			t.Errorf("Authorization = %q", r.Header.Get("Authorization"))
		}
	}
}

func TestReviewPostForgejoRefusesBeforeCalling(t *testing.T) {
	fake, base := listForgejo(t, "tok")
	review := `{"event":"COMMENT","commit_id":"` + forgejoReviewHead + `","body":"summary"}`
	for name, input := range map[string]string{
		"approve":      `{"pr":"` + base + `/owner/app/pulls/7","review":{"event":"APPROVE","commit_id":"` + forgejoReviewHead + `","body":"ok"}}`,
		"github pr":    `{"pr":"https://github.com/owner/app/pull/7","review":` + review + `}`,
		"unlisted":     `{"pr":"https://git.example.com/owner/app/pulls/7","review":` + review + `}`,
		"issue url":    `{"pr":"` + base + `/owner/app/issues/7","review":` + review + `}`,
		"not json":     `{"pr":`,
		"short commit": `{"pr":"` + base + `/owner/app/pulls/7","review":{"event":"COMMENT","commit_id":"42c4fa4","body":"b"}}`,
	} {
		if _, _, err := executeCLI(t, Deps{In: strings.NewReader(input)}, "review", "post-forgejo"); err == nil {
			t.Errorf("%s: post-forgejo accepted %s", name, input)
		}
	}
	if posts := fake.posts(); len(posts) != 0 {
		t.Errorf("refused reviews still posted: %+v", posts)
	}
}

func TestReviewPostForgejoNeedsAToken(t *testing.T) {
	_, base := listForgejo(t, "")
	input := `{"pr":"` + base + `/owner/app/pulls/7","review":{"event":"COMMENT","commit_id":"` + forgejoReviewHead + `","body":"b"}}`
	_, _, err := executeCLI(t, Deps{In: strings.NewReader(input)}, "review", "post-forgejo")
	if err == nil || !strings.Contains(err.Error(), "no Forgejo token") {
		t.Fatalf("err = %v, want the missing-token message", err)
	}
}

func TestReviewViewForgejoPrintsTheMergeBase(t *testing.T) {
	_, base := listForgejo(t, "tok")
	out, _, err := executeCLI(t, Deps{}, "review", "view-forgejo", base+"/owner/app/pulls/7")
	if err != nil {
		t.Fatalf("view-forgejo: %v", err)
	}
	var view map[string]any
	if err := json.Unmarshal([]byte(out), &view); err != nil {
		t.Fatalf("output %q: %v", out, err)
	}
	for k, want := range map[string]any{
		"number": float64(7), "baseRef": "main", "baseSha": "basesha", "headRef": "feat",
		"headSha": forgejoReviewHead, "mergeBase": "mergebase", "author": "alice", "body": "why",
	} {
		if view[k] != want {
			t.Errorf("%s = %v, want %v", k, view[k], want)
		}
	}
	if _, _, err := executeCLI(t, Deps{}, "review", "view-forgejo", "https://github.com/owner/app/pull/7"); err == nil {
		t.Error("view-forgejo accepted a GitHub PR")
	}
}

// The run guard post-github gained upstream (#9826) also guards post-forgejo:
// a stale Codex task must not post to Forgejo.
func TestCodexReviewPostForgejoChecksRunBeforeProviderCall(t *testing.T) {
	fake, base := listForgejo(t, "tok")
	cfg := setReviewEnv(t)
	t.Setenv("AO_REVIEW_HARNESS", "codex")
	t.Setenv("AO_REVIEW_WORKER_SESSION_ID", "mer-1")
	pr := base + "/owner/app/pulls/7"
	active := `{"id":"retry","sessionId":"mer-1","status":"running","prUrl":"` + pr + `","targetSha":"` + forgejoReviewHead + `"}`
	failed := `{"id":"original","sessionId":"mer-1","status":"failed","prUrl":"` + pr + `","targetSha":"` + forgejoReviewHead + `"}`
	runs := `{"runs":[` + active + "," + failed + `]}`
	other := "0123456789012345678901234567890123456789"
	for _, tc := range []struct {
		name, run, pr, commit, wantError string
		session                          []string
		harness                          string
	}{
		{"failed old run beside an active retry", "original", pr, forgejoReviewHead, "is not active; skip this task", nil, "codex"},
		{"unknown run", "missing", pr, forgejoReviewHead, "is not active", nil, "codex"},
		{"missing run id", "", pr, forgejoReviewHead, "runId and commit_id are required", nil, "codex"},
		{"wrong commit", "retry", pr, other, "does not match the Forgejo PR and commit", nil, "codex"},
		{"wrong PR", "retry", base + "/owner/app/pulls/8", forgejoReviewHead, "does not match the Forgejo PR and commit", nil, "codex"},
		{"explicit worker conflicts with ambient", "retry", pr, forgejoReviewHead, "does not match the reviewer worker", []string{"--session", "other"}, "codex"},
		{"run id alone opts in", "original", pr, forgejoReviewHead, "is not active; skip this task", nil, ""},
		{"active retry", "retry", pr, forgejoReviewHead, "", nil, "codex"},
		{"explicit worker", "retry", pr + "/", forgejoReviewHead, "", []string{"--session", "mer-1"}, ""},
	} {
		t.Run(tc.name, func(t *testing.T) {
			t.Setenv("AO_REVIEW_HARNESS", tc.harness)
			srv, capture := reviewServer(t, http.StatusOK, runs)
			writeRunFileFor(t, cfg, srv)
			before := len(fake.posts())
			input, err := json.Marshal(map[string]any{
				"pr":     tc.pr,
				"runId":  tc.run,
				"review": map[string]string{"event": "COMMENT", "commit_id": tc.commit, "body": "summary"},
			})
			if err != nil {
				t.Fatal(err)
			}
			deps := aliveDeps()
			deps.In = strings.NewReader(string(input))
			out, _, err := executeCLI(t, deps, append([]string{"review", "post-forgejo"}, tc.session...)...)
			if tc.wantError != "" {
				if err == nil || !strings.Contains(err.Error(), tc.wantError) {
					t.Fatalf("got %q, %v; want %q", out, err, tc.wantError)
				}
				if got := len(fake.posts()); got != before {
					t.Fatalf("blocked run reached Forgejo: %d posts", got-before)
				}
				return
			}
			if err != nil || out != "55\n" {
				t.Fatalf("post = %q, %v; want review id 55", out, err)
			}
			if capture.method != http.MethodGet || capture.path != "/api/v1/sessions/mer-1/reviews" {
				t.Fatalf("run lookup = %s %s", capture.method, capture.path)
			}
			if got := len(fake.posts()); got != before+1 {
				t.Fatalf("expected one Forgejo post, got %d", got-before)
			}
		})
	}
}
