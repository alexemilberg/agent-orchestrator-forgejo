# Forgejo/Gitea support: plan

Fork-only document. See [`FORK.md`](../../FORK.md) for branch and hygiene rules.

## Goal

AO tracks Forgejo pull requests the way it tracks GitHub PRs and GitLab MRs:
CI status, reviews, and merge conflicts on the board, with failed CI and review
comments routed to the worker session that owns the branch. Codeberg works out
of the box; self-hosted Forgejo and Gitea instances work once listed.

"Forgejo" below means Forgejo and Gitea: AO uses the Gitea-compatible API v1.

## Configuration

| Variable | Meaning |
|---|---|
| `AO_FORGEJO_HOSTS` | Comma-separated Forgejo/Gitea hosts. Each entry is the web/API authority, `host` or `host:port`, optionally prefixed with `https://` (the default) or, for loopback hosts only, `http://`. `codeberg.org` is always included. |
| `AO_FORGEJO_TOKEN` | Default API token. Also read, in order: `FORGEJO_TOKEN`, `GITEA_TOKEN`. |
| `AO_FORGEJO_HOST_TOKENS` | `host=token,host=token` per-host overrides. |

- AO sends a token only to a listed host (or codeberg.org).
- API base: `<scheme>://<authority>/api/v1`; header `Authorization: token <t>`.
- Plain HTTP is allowed only for `localhost`, `127.0.0.1` and `[::1]`
  (`http://localhost:3000`), so the token never leaves the machine. This is for
  a local test instance. An `http://` entry for any other host is rejected,
  and the host is then not treated as Forgejo at all. PR URLs on such a
  loopback host can be claimed over http (`service/session/claim_pr.go`).
- **Configuration is env-only.** The daemon and the `ao` CLI each read
  `AO_FORGEJO_HOSTS` from their own environment. For a self-hosted instance,
  set it for the daemon (or the desktop app that starts it) **and** in the
  shell where you run `ao`. Without it in the shell, full PR URLs still work
  (`ao session claim-pr https://host/owner/repo/pulls/7`), but numeric refs
  (`ao session claim-pr 7`) on a self-hosted instance do not. Codeberg needs
  no configuration.

### Host matching

Remotes are matched to configured hosts by **hostname**, not port. A Forgejo
server usually serves SSH on another port than HTTPS (the Docker image uses
2222 for SSH, 3000 for HTTP), so `ssh://git@git.example.com:2222/o/r.git` must
map to the configured entry `git.example.com:3000`. The configured entry, not
the remote's port, sets the repository's host and API base. If two configured
entries share a hostname, the first one wins.

## API mapping (Forgejo API v1)

Verify field names against the instance's `/api/swagger` when testing.

| AO need | Endpoint | Notes |
|---|---|---|
| List guard | `GET /repos/{o}/{r}/pulls?state=open&sort=recentupdate&limit=1` | sha256 of the body is the "ETag" (Gitea sends no ETag on API JSON). |
| List PRs | `GET /repos/{o}/{r}/pulls?state=all&sort=recentupdate&limit=50&page=N` | No `updated_after` filter: stop paging once `updated_at` is older than the cursor. Server caps page size (`MAX_RESPONSE_ITEMS`, default 50). Max 10 pages. |
| PR detail | `GET /repos/{o}/{r}/pulls/{n}` | `id` is the stable `ProviderID`. `draft` when present, else WIP title prefix (`WIP:`, `[WIP]`, `Draft:`). Fork when `head.repo.id != base.repo.id`; `head.repo` may be null for a deleted fork. |
| CI guard | `GET /repos/{o}/{r}/commits/{sha}/status` | sha256 of the body. |
| CI | same | Combined `state` + `statuses[]` (latest per context). Item field is `status` (some versions `state`): decode both. Forgejo Actions posts one status per job, context `workflow / job (event)`. |
| CI log tail | none in phase 1 | `LogTail` = status `description` + `target_url`. The observer only fetches logs for failed checks with an empty `LogTail`, so `FetchFailedCheckLogTail` is never called. |
| Reviews | `GET .../pulls/{n}/reviews` | `APPROVED`, `REQUEST_CHANGES`, `COMMENT`, `PENDING`, `REQUEST_REVIEW`. Skip `dismissed`. |
| Review threads | `GET .../pulls/{n}/reviews/{id}/comments` | One call per review. Group by path + original position; root = lowest comment id. Resolved when any comment has a non-null `resolver`. |
| Identity | `GET /user` | `login`. |
| Merge (phase 2) | `POST .../pulls/{n}/merge` | `{"Do":"merge"\|"squash"\|"rebase","head_commit_id":"<sha>"}` |
| Comment (phase 2) | `POST /repos/{o}/{r}/issues/{n}/comments` | |
| Request review (phase 2) | `POST .../pulls/{n}/requested_reviewers` | |
| Issues (phase 3) | `GET /repos/{o}/{r}/issues?type=issues&state=open&assigned_by=<user>` | |

PR URL: `https://<host>/<owner>/<repo>/pulls/<n>`. Head ref:
`refs/pull/<n>/head` (same as GitHub, so `service/session/pr_files.go` needs no
change). Repositories are always `owner/repo`; there are no nested groups.

## State mapping

- **PR:** open + draft → draft; open → open; `merged` → merged; otherwise closed.
- **CI** (combined `state`, or unknown when `total_count` is 0): `success` →
  passing; `failure`/`error` → failing; `pending` → pending; `warning` →
  passing. Per status: success/warning/skipped → passed, failure/error →
  failed, pending → queued.
- **Review decision** (each user's latest non-dismissed `APPROVED` or
  `REQUEST_CHANGES`; `COMMENT` does not override an earlier approval): any
  `REQUEST_CHANGES` → changes_requested; else any `APPROVED` → approved; else
  pending `requested_reviewers` → review_required; else none.
- **Mergeability.** Gitea's `mergeable` is also false while the merge check is
  running and for WIP/draft PRs, so `false` alone does not mean a conflict:
  - not open → unknown;
  - draft → blocked (`draft`);
  - `mergeable=false`, not draft → **unknown** at first; **conflicting**
    (blocker `conflicts`) once it has stayed false for the same head SHA for
    60 seconds (small per-PR memo in the provider);
  - otherwise mergeable, unless CI failing (`ci_failing`), changes requested
    (`changes_requested`) or review required (`review_required`) → blocked.
- **Bots:** `[bot]` / `-bot` suffix, plus known names (`renovate`,
  `forgejo-actions`, `gitea-actions`, `ghost`).

## Code layout

New files:

- `backend/internal/domain/forgejo_hosts.go`: `IsForgejoHost`, `ForgejoHostsFromEnv`.
- `backend/internal/adapters/scm/forgejo/`: `doc.go`, `auth.go`, `client.go`,
  `provider.go`, `observer_provider.go`, tests with `httptest`.
- `backend/internal/daemon/forgejo_wiring.go`: builds the provider; returns nil
  when no Forgejo token is configured, so Forgejo repos are simply not observed.

Upstream touch points (each marked `// forgejo:`):

| File | Change |
|---|---|
| `domain/repository_identity.go` | `RepositoryProvider` returns `forgejo` for Forgejo hosts before the GitLab fallback; `ParseRepositoryIdentity` requires `owner/repo` for Forgejo, as for GitHub. |
| `domain/change_request.go` | Accept `/<owner>/<repo>/pulls/<n>`; canonical path the same. |
| `service/session/claim_pr.go` | `parsePRURL`: Forgejo `/pulls/<n>` branch; plain http for loopback Forgejo hosts. |
| `cli/pr_ref.go` | Parse `/pulls/<n>` URLs by path shape; numeric refs use `domain.IsForgejoHost`. |
| `service/review/review.go` | `providerFromPRURL`: `/pulls/` → forgejo. |
| `daemon/scm_wiring.go` | Register Forgejo in `startSCMObserver` and `newMultiSCMProvider` (merger in phase 2). |

Not changed: `observe/scm` (provider-neutral; terminal reconciliation is
GitHub-only and not needed with `state=all`), `adapters/scm/multi`,
`pr_files.go`, and the telemetry classifiers (`service/project/service.go`,
`daemon/usage_telemetry.go`), which report Forgejo as "other" or omit it.

Issue context (checked in phase 1): with the provider registered,
`service/session/issue_context.go` labels a Forgejo origin with tracker
provider `forgejo`. Until phase 3 the multi tracker has no `forgejo` entry,
`tracker.Get` fails, and the spawn proceeds without issue context. Before,
an unclassified Codeberg origin fell back to the GitHub tracker and could
fetch an unrelated github.com issue with the same `owner/repo#N`. Phase 3
must also teach `normalizeTrackerHost` to keep Forgejo hosts (it keeps only
GitLab's).

PR actions on Forgejo PRs (merge, request review, resolve thread) return
"unknown provider" / unsupported errors until phase 2: Forgejo is registered
in the reader (`newMultiSCMProvider`) but not yet in `newMultiSCMMerger`.

## Phases

1. **Observe** (`forgejo/phase-1`): host detection, URL parsing, the adapter's
   observer methods, wiring. Unit tests with `httptest`, then a manual test.
2. **Act:** merge, comment, request review (multi merger + PR actions).
   Resolving review threads has no Forgejo API: return `ports.ErrSCMUnsupported`.
3. **Issue intake:** `adapters/tracker/forgejo`, `--tracker-provider forgejo`.
4. **UI polish:** the desktop app must not label Forgejo PRs as GitLab.

## Testing

- Unit: `cd backend && go test ./internal/adapters/scm/forgejo/... ./internal/domain/... ./internal/daemon/... ./internal/service/session/... ./internal/cli/...`
- Then `go test ./...` and `npm run lint` (golangci-lint v2.14.0). On Windows,
  compare against the baseline in `FORK.md`.
- Manual: a throwaway Forgejo in Docker (`codeberg.org/forgejo/forgejo`), a
  repository with an Actions workflow and a runner, an AO project pointing at
  it, and a PR opened by a worker.

## Decisions

- Configuration is env-only (documented above).
- Conflicts are reported only after `mergeable=false` holds for 60 seconds.
  The observer does not re-fetch a PR just because its mergeability is
  unknown, so the conflict appears on the PR's next refresh after that: a
  push, a CI change, or at the latest the observer's 5-minute maximum age.
- Plain HTTP only for loopback hosts, for the local Docker test instance.
