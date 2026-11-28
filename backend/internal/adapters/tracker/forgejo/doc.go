// Package forgejo implements the ports.Tracker outbound port for Forgejo and
// Gitea issues (API v1), including Codeberg. It is read-only, like the
// GitHub and GitLab trackers:
//
//   - Get reads one issue: GET /repos/{owner}/{repo}/issues/{n}.
//   - List reads a repository's issues: GET /repos/{owner}/{repo}/issues
//     with type=issues (the endpoint also returns pull requests otherwise),
//     the state, labels, and assigned_by for a specific assignee. The intake
//     loop's "*" and "none" assignee rules are applied by the caller.
//   - Preflight checks every configured instance's token with GET /user.
//
// A Forgejo TrackerID or TrackerRepo always carries Host, the instance's
// configured authority ("codeberg.org", "git.example.com:3000"). API access
// goes through the Forgejo SCM provider (adapters/scm/forgejo), so the
// tracker shares its host allowlist (AO_FORGEJO_HOSTS plus codeberg.org),
// per-host tokens, plain-HTTP-only-on-loopback rule and redirect guard; a
// token is never sent to an unlisted host.
//
// # State mapping
//
// Forgejo issues are open or closed, without a close reason:
//
//   - closed                         -> done
//   - open + "in-review" label       -> review
//   - open + "in-progress" label     -> in_progress
//   - otherwise                      -> open
package forgejo
