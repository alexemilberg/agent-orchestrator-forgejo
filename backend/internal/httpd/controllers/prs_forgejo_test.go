package controllers

// forgejo: fork-only tests for the SCM_UNSUPPORTED message.

import (
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/aoagents/agent-orchestrator/backend/internal/ports"
	prsvc "github.com/aoagents/agent-orchestrator/backend/internal/service/pr"
)

func TestWritePRErrorShowsTheProvidersUnsupportedReason(t *testing.T) {
	for _, tc := range []struct {
		err  error
		want string
	}{
		{fmt.Errorf("%w: %w", prsvc.ErrUnsupported, &ports.SCMUnsupportedError{Reason: "Forgejo has no API to resolve review conversations"}), "Forgejo has no API to resolve review conversations"},
		{fmt.Errorf("%w: %w", prsvc.ErrUnsupported, ports.ErrSCMUnsupported), defaultUnsupportedMessage},
	} {
		rec := httptest.NewRecorder()
		writePRError(rec, httptest.NewRequest(http.MethodPost, "/api/v1/prs/7/resolve-comments", nil), tc.err)
		var body struct {
			Code    string `json:"code"`
			Message string `json:"message"`
		}
		if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil {
			t.Fatal(err)
		}
		if rec.Code != http.StatusNotImplemented || body.Code != "SCM_UNSUPPORTED" || body.Message != tc.want {
			t.Errorf("writePRError(%v) = %d %+v, want 501 SCM_UNSUPPORTED %q", tc.err, rec.Code, body, tc.want)
		}
	}
}
