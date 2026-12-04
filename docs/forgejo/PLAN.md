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
| Merge (phase 2) | `POST .../pulls/{n}/merge` | `{"Do":"merge"\|"squash"\|"rebase","head_commit_id":"<sha>"}`. `200` with an empty body: the merge commit is read back from the PR's `merge_commit_sha`. `409 "head out of date"` → head changed; other `409` (conflicts) → head changed if the live head moved, else not mergeable; `405` (WIP, not mergeable, style not allowed) → not mergeable; `404` → not found. |
| Comment (phase 2) | `POST /repos/{o}/{r}/issues/{n}/comments` | `{"body"}`; `201` with the comment. |
| Thread reply (phase 2) | `POST .../pulls/{n}/reviews/{review_id}/comments` | `{"body","path","new_position","old_position"}` copied from the thread's root comment (found by walking the PR's reviews). Adds the reply to the root's review, which is what Forgejo's own "Reply" does; it renders inside the conversation. A new review with one comment at the same line (`POST .../reviews`) shows as a separate "reviewed" block instead. |
| Request review (phase 2) | `POST .../pulls/{n}/requested_reviewers` | `{"reviewers":["<login>"]}`; `201`. Unknown user `404`, the PR's author `422`; re-requesting is a no-op `201 []`. |
| Native review (reviewer) | `POST .../pulls/{n}/reviews` | `{"event":"COMMENT","body","commit_id","comments":[{"path","body","new_position","old_position"}]}`; positions are file line numbers (`new_position` for the new file, `old_position` for a deleted line). Returns the review with `id`. See "Native reviewer". |
| Close / reopen (phase 2) | `PATCH .../pulls/{n}` | `{"state":"closed"\|"open"}`; `201` with the PR even when Forgejo ignores the change, so the returned `state` is checked. No draft field: ready/draft are unsupported. |
| Resolve thread | none | Not in the 14.0.3 or 17.0.2 API (only `resolver` is readable): unsupported with a message. |
| Head checks (no-checks merge) | `GET .../commits/{sha}/status`, `GET .../actions/runs?head_sha=`, `GET .../git/commits/{sha}` | Statuses, Actions runs and commit date for the head; see "Resolved threads and no-checks merges". |
| Issue (phase 3) | `GET /repos/{o}/{r}/issues/{n}` | Issues and PRs share numbers; like GitHub, `Get` returns whichever the number names. |
| Issues (phase 3) | `GET /repos/{o}/{r}/issues?type=issues&state=open\|closed\|all&labels=a,b&assigned_by=<user>&limit=50` | `type=issues` keeps PRs out (rows with `pull_request` are dropped too). `assigned_by` only for a username; intake's `*` and `none` are applied by the caller. Link pagination, at most 10 pages; more is an error unless `Limit` stops earlier. |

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
  `provider.go`, `observer_provider.go`, `actions.go` (phase 2: merge, comment,
  review request, state, resolve), `head_checks.go` (no-checks merges),
  `threads_memo.go` (cheap periodic thread polls), tests with `httptest`.
- `backend/internal/observe/scm/observer_forgejo.go`: which PRs get the
  periodic review-thread poll.
- `backend/internal/daemon/forgejo_wiring.go`: builds the provider (observer,
  reader and merger each get one); returns nil when no Forgejo token is
  configured, so Forgejo repos are simply not observed.
- `backend/internal/ports/scm_unsupported_forgejo.go`: `SCMUnsupportedError`,
  an `ErrSCMUnsupported` that carries a reason a person can act on.
- `backend/internal/httpd/controllers/prs_forgejo.go`: `unsupportedMessage`
  picks that reason for the `SCM_UNSUPPORTED` envelope.
- Phase 3: `backend/internal/adapters/tracker/forgejo/` (the issue tracker),
  `adapters/scm/forgejo/tracker_access.go` (the SCM provider's API access it
  reuses), `domain/tracker_forgejo.go` (`TrackerProviderForgejo`),
  `service/session/issue_context_forgejo.go` and
  `observe/trackerintake/observer_forgejo.go` (Forgejo issue references and
  hosts).
- Phase 4: `frontend/src/renderer/lib/forgejo.ts` (the desktop app's Forgejo
  URL, label and issue-link rules) and `lib/forgejo.test.ts`.

Upstream touch points (each marked `// forgejo:`):

| File | Change |
|---|---|
| `domain/repository_identity.go` | `RepositoryProvider` returns `forgejo` for Forgejo hosts before the GitLab fallback; `ParseRepositoryIdentity` requires `owner/repo` for Forgejo, as for GitHub. |
| `domain/change_request.go` | Accept `/<owner>/<repo>/pulls/<n>`; canonical path the same. |
| `service/session/claim_pr.go` | `parsePRURL`: Forgejo `/pulls/<n>` branch; plain http for loopback Forgejo hosts. `prURLFromParts`: Forgejo refs become `<scheme>://<configured authority>/<owner>/<repo>/pulls/<n>`, so a numeric ref on an SSH origin gets the web port. `requireSameRepo`: a Forgejo PR matches its origin by hostname, whatever port the origin uses. |
| `cli/pr_ref.go` | Parse `/pulls/<n>` URLs by path shape; numeric refs use `domain.IsForgejoHost`. |
| `service/review/review.go` | `providerFromPRURL`: `/pulls/` → forgejo. |
| `daemon/scm_wiring.go` | Register Forgejo in `startSCMObserver`, `newMultiSCMProvider` and (phase 2) `newMultiSCMMerger`. |
| `observe/scm/observer.go` | `selectRefreshCandidates`: tracked Forgejo PRs keep the `DefaultPRMaxAge` refresh even when absent from an incremental listing (see "Conflict detection"). `needsReviewRefresh`: Forgejo PRs get the periodic review-thread poll (see "Resolved threads and no-checks merges"). |
| `service/pr/action_service.go` | Phase 2: `mapResolveError` maps `ErrSCMUnsupported` to `ErrUnsupported` (was a generic 500 `PR_OPERATION_FAILED`). |
| `httpd/controllers/prs.go` | Phase 2: the `SCM_UNSUPPORTED` envelope uses the provider's reason when it gives one, else upstream's generic message. |
| `domain/tracker.go` | Phase 3: `InferTrackerProvider` returns `forgejo` for listed Forgejo hosts before the GitLab fallback; intake config accepts `forgejo`. |
| `daemon/tracker_wiring.go` | Phase 3: register the Forgejo tracker in `newMultiTracker`. |
| `service/session/issue_context.go` | Phase 3: Forgejo issue URLs and `owner/repo#N` on a Forgejo project resolve on that instance; `normalizeTrackerHost` keeps the Forgejo authority. |
| `observe/trackerintake/observer.go` | Phase 3: `repoHostFromOrigin` returns the Forgejo instance's authority. |
| `cli/spawn.go`, `cli/project.go` | Phase 3: `--tracker-provider forgejo`; help texts. |
| `domain/tracker.go`, `httpd/controllers/dto.go` | Phase 4: `forgejo` in the `enum` tags of the intake provider, `SpawnSessionRequest.trackerProvider`, `SessionPRSummary.provider` and `SessionPRReference.provider`; `openapi.yaml` and `frontend/src/api/schema.ts` regenerated. |
| `frontend/src/renderer/lib/pr-display.ts` | Phase 4: a `/pulls/<n>` URL is a Forgejo PR before its summary loads, is canonicalized for de-duplication, and "Forgejo currently reports…" names the forge. |
| `packages/shared/review/review-comments.ts` | Phase 4: `prRepositoryFromUrl` reads `owner/repo` from `/pulls/<n>`. |
| `frontend/src/renderer/components/review/ReviewComments.tsx` | Phase 4: "Open PR on Forgejo" / "Open on Forgejo" (was "…on GitHub"). |
| `frontend/src/renderer/components/PRTabPane.tsx`, `PRComments.tsx` | Phase 4: "Open on Forgejo" for a Forgejo PR; GitLab keeps upstream's "Open on GitHub", which upstream's tests pin. |
| `frontend/src/renderer/types/workspace.ts` | Phase 4: `trackerIssueLink` links `forgejo:owner/repo#N@host` intake ids, and `owner/repo#N` or issue URLs on a project whose forge is `forgejo`. |
| `frontend/src/renderer/i18n/*.json` | Phase 4: `inspector.review.openOnForgejo`, `inspector.review.openPROnForgejo` in every locale. |

Not changed: the rest of `observe/scm` (terminal reconciliation is
GitHub-only and not needed with `state=all`), `adapters/scm/multi` (it
routes comments, review requests, state changes and resolves to any provider
that implements the port),
`pr_files.go`, and the telemetry classifiers (`service/project/service.go`,
`daemon/usage_telemetry.go`), which report Forgejo as "other" or omit it.

Issues (phase 3): the multi tracker has a `forgejo` entry when a Forgejo
token is configured. A Forgejo `TrackerID`/`TrackerRepo` always carries
`Host`, the instance's configured authority (no default instance), so an SSH
remote on port 2222 still maps to the web/API host, and a host that is not
listed is refused before any request.

- `ao spawn --issue` on a Forgejo project: a plain number (`42`), a Forgejo
  issue URL (`https://host/owner/repo/issues/42`, plain http only for a
  loopback host listed with `http://`), or `owner/repo#42`. Upstream reads
  `owner/repo#N` as a GitHub issue whatever the project; on a project whose
  origin is a listed Forgejo host it now names an issue on that instance.
  The issue's title, URL, labels, assignees and body become the session's
  issue context.
- Issue intake (`AO_TRACKER_INTAKE=on`, `ao project set-config <id>
  --tracker-intake --tracker-assignee <user>`): the provider is inferred from
  the origin, so nothing Forgejo-specific is set. Each open issue assigned to
  the user starts a worker; the session's issue id is
  `forgejo:owner/repo#N@host`.
- `--tracker-provider forgejo` is accepted, but rarely matters: it is only a
  fallback for an origin the SCM provider cannot classify, and such an
  origin is not a listed Forgejo host.
- Limits: like upstream, scp remotes are only recognised with the `git@`
  user. (The OpenAPI enums for `trackerProvider` and the intake provider list
  `forgejo` since phase 4.)

PR actions (phase 2): merge, comment (top-level and thread reply), request
review, close and reopen work on Forgejo PRs. These return `SCM_UNSUPPORTED`
(HTTP 501) with a plain reason, which `ao pr resolve-comments` prints:

- resolve thread: "Forgejo has no API to resolve review conversations;
  resolve them in the Forgejo web UI";
- ready / draft: Forgejo drafts are only a `WIP:` title prefix.

Not in phase 2: auto-merge (AO's merge flow refuses until CI passes, so it
would need upstream service/API/CLI changes), merge queues (Forgejo has none),
comment attachments.

## Phases

1. **Observe** (`forgejo/phase-1`): host detection, URL parsing, the adapter's
   observer methods, wiring. Unit tests with `httptest`, then a manual test.
2. **Act** (`forgejo/phase-2`): merge, comment, request review, close/reopen
   (multi merger + PR actions). Resolving review threads and ready/draft have
   no Forgejo API: `ports.ErrSCMUnsupported` with a reason.
3. **Issue intake** (`forgejo/phase-3`): `adapters/tracker/forgejo`, issue
   context for `ao spawn --issue`, intake, `--tracker-provider forgejo`.
4. **UI polish** (`forgejo/phase-4-ui`): `forgejo` in the API's provider
   enums and the desktop app's generated types; Forgejo PRs and issues are
   named and linked as Forgejo (see "Desktop app").

## Desktop app (phase 4)

The daemon reports `provider: "forgejo"` for Forgejo PRs; the OpenAPI
document and `schema.ts` now say so. In the desktop app:

- A Forgejo PR is labelled Forgejo: "Open PR on Forgejo" / "Open on Forgejo"
  in the review comments, the PR tab and its comment menus, and "Forgejo
  currently reports this pull request can't be merged". Before the daemon's
  summary loads, a `/owner/repo/pulls/N` URL already reads as Forgejo, so no
  GitHub-only request is made for it.
- Forgejo PR URLs are canonicalized like GitHub's and GitLab's, so two
  Forgejo PRs with the same number in different repositories stay two cards.
- Board issue links: intake ids `forgejo:owner/repo#N@host` link to
  `<origin>/owner/repo/issues/N`. The app cannot see the configured scheme,
  so the origin is `http://` for `localhost`, `127.0.0.1` and `[::1]` (the
  only hosts the daemon allows over http) and `https://` otherwise. Manual
  `owner/repo#N` refs and issue URLs link when the project's intake provider
  is `forgejo`; an SSH origin with a port gives no link, as for GitLab.

Still GitHub-only in the app, as for GitLab (each gated on
`provider === "github"` upstream): posting comments and replies from the PR
tab, stacks, drawing review threads in the session diff, the opener's
profile link and the GitHub logo.

## Testing

- Unit: `cd backend && go test ./internal/adapters/scm/forgejo/... ./internal/adapters/tracker/forgejo/... ./internal/observe/trackerintake/... ./internal/domain/... ./internal/daemon/... ./internal/service/session/... ./internal/service/pr/... ./internal/httpd/controllers/... ./internal/ports/... ./internal/cli/...`
- Then `go test ./...` and `npm run lint` (golangci-lint v2.14.0). On Windows,
  compare against the baseline in `FORK.md`.
- Manual: a throwaway Forgejo in Docker (`codeberg.org/forgejo/forgejo`, or
  `data.forgejo.org/forgejo/forgejo` when codeberg.org's registry fails), a
  repository with an Actions workflow and a runner, an AO project pointing at
  it, and a PR opened by a worker.

### Phase 3 test, 2026-11-28

- Unit tests: the tracker adapter against an `httptest` instance (get,
  state mapping, list query, PR filtering, assignee rules, pagination and
  limit, host refusal without a request, preflight caching), provider
  inference and intake config, `trackerRepo` for Forgejo origins,
  `--issue` resolution (numbers, URLs, `owner/repo#N`, rejected shapes) and
  issue context, the multi tracker routing, and the CLI flag.
- `go test -json ./...` on `main` and on the phase 3 commit, failures
  compared by name: none only on phase 3 (476 shared).
- The issues-list parameters (`type`, `state`, `labels`, `assigned_by`,
  `page`, `limit`) are in the 14.0.3 swagger. On 14.0.3, `assigned_by`
  without `type=issues` also returns PRs assigned to the user.

Live test, 2026-11-28, throwaway Forgejo 14.0.3 in Docker, isolated fork
daemon with `AO_TRACKER_INTAKE=on`, Claude Code (Haiku) workers told to
reply and wait. Repository `aoadmin/demo`: #1 open, assigned to the token's
user `aoadmin`, label `bug`; #2 open, unassigned; #3 assigned to `aoadmin`
but closed; #4 open, assigned to `rev`; PR #5 assigned to `aoadmin`.

| Scenario | AO result |
|---|---|
| `ao spawn --issue 2` | Worker's first message carried the issue context: `aoadmin/demo#2`, title, state, URL and body. |
| `ao spawn --issue http://localhost:3300/aoadmin/demo/issues/4` | Context for #4 (assignee `rev`). |
| `ao spawn --issue aoadmin/demo#1` | Context for #1 on the Forgejo instance (label, assignee), not a github.com lookup. |
| `ao project set-config demo --tracker-intake --tracker-assignee aoadmin` | Within 45s one worker started, issue id `forgejo:aoadmin/demo#1@localhost:3300`, prompt "Work on tracker issue …" with #1's title, URL, labels, assignees and body. None for #2, #3, #4 or PR #5. |
| Intake polls after #1 was closed | Every minute, `GET .../issues?assigned_by=aoadmin&limit=50&state=open&type=issues`; no further worker. |

As upstream, intake skips an issue only while a session for it is still
running: stopping the intake worker makes the open issue eligible again on
the next poll.

### Manual test, 2026-11-22 (Forgejo 17.0.2, runner 13.2.2)

Isolated fork daemon (own `AO_DATA_DIR`, port 3037), one Claude Code worker,
PRs pushed from the worker's branch as the token's user.

| Scenario | AO result |
|---|---|
| PR opened from the worker branch | Discovered and attached automatically within one poll; provider, author, branches, diff stats correct. |
| CI pass / pending / fail | Passing → pending → failing. The failure (check, description, link) was injected into the worker, which fixed it and pushed; CI back to passing. No log fetch was attempted. |
| Request changes + inline comment | `changes_requested` within one poll; the thread on the 2-minute review refresh, injected with path, line, author and link. The worker fixed and pushed. |
| Approval | `approved`. |
| Conflict after the PR itself changed | Unknown first, conflicting after the delay; injected; the worker rebased and force-pushed its branch; mergeable again. |
| Conflict caused only by a push to `main` | Unknown about 20s after the push, conflicting about 90s later (after the fixes below); injected and resolved by the worker. |
| Merge (on Forgejo) | `merged`; session status `merged`. |

Found and fixed during the test: Forgejo Actions posts a **relative**
`target_url`, now resolved against the instance's web root; and a conflict
caused only by a base-branch push was **never observed** (next section).

### Conflict detection

Forgejo's `mergeable` flips when the base branch moves, without changing the
PR's `updated_at`, so the PR does not reappear in the incremental listing.
The observer only gives unlisted PRs the `DefaultPRMaxAge` refresh when the
repository has no cursor; with one, it leaves them to terminal
reconciliation, which is GitHub-only. Upstream GitLab has the same gap
(candidate upstream issue). The fork closes it in two places:

- `observe/scm/observer.go` (one marked line): unlisted tracked Forgejo PRs
  keep the max-age refresh, so a base-move conflict is seen within 5 minutes.
- The adapter's `CommitChecksGuard` hash changes once a PR head has held
  `mergeable=false` for the 60s delay, so the observer re-fetches it on the
  next poll to confirm the conflict rather than 5 minutes later.

In practice the list guard often notices first: it hashes the most recently
updated PR, whose `mergeable` flag is part of the body.

### Manual test, phase 2, 2026-11-22 (Forgejo 14.0.3, runner 13.2.2)

Same setup as phase 1, on the user's Forgejo version. Five PRs pushed under
the worker's branch namespace, each with passing Actions CI; actions driven
through the daemon HTTP API and `ao pr resolve-comments`.

| Scenario | AO result |
|---|---|
| Merge, squash / merge / rebase | `merged`; `main` got one squash commit, a merge commit, and the two rebased commits on a linear history; `merge_commit_sha` read back for each. |
| Merge right after another merge moved `main` | `422 PR_PRECONDITIONS_UNMET` for a few seconds while Forgejo re-checks mergeability (`mergeable=false` reads as unknown), then merges. Retry. |
| Merge with a stale head (pushed after the SHA was read) | `409 PR_HEAD_CHANGED`, PR left open. The service's fresh re-read caught it first; the adapter's own `head_commit_id` guard was checked directly against the instance: Forgejo's `409 "head out of date"` → `ErrSCMHeadChanged`. |
| Top-level comment | Posted; id and link returned. |
| Thread reply | Posted into the reviewer's conversation (rendered inside it in the UI). Unknown thread: `422 REVIEW_THREAD_NOT_FOUND`. |
| Request review (`reviews/rerequest`) | Reviewer requested on Forgejo; decision `changes_requested` → `review_required`. |
| Close, reopen | Both applied. |
| Ready (WIP PR), draft | `501 SCM_UNSUPPORTED` with the WIP-prefix message. |
| `ao pr resolve-comments` | Exit 1 with "Forgejo has no API to resolve review conversations; resolve them in the Forgejo web UI (SCM_UNSUPPORTED)". |
| Conversation resolved in the Forgejo UI | `resolver` is set on the thread's root comment only, which the observer reads as resolved. AO noticed it only when the PR changed; fixed below. |

### Resolved threads and no-checks merges (fixed after the phase 2 test)

Two problems the phase 2 test found, both fixed on `forgejo/phase-2`:

**Threads resolved in the Forgejo UI were noticed late.** Resolving a
conversation changes neither the PR's `updated_at` nor its review decision
(nor the reviews list), and the observer only re-fetched review threads when
the decision is `changes_requested` (every 2 minutes), when the decision
changed, or when `updated_at` moved. So AO kept showing the thread as open
until something else changed the PR. Fix:

- `observe/scm/observer.go` (one marked condition in `needsReviewRefresh`,
  helper in `observer_forgejo.go`): every tracked open Forgejo PR gets the
  same periodic thread poll (`DefaultReviewInterval`, 2 minutes) as a PR with
  changes requested.
- The adapter keeps that poll cheap (`threads_memo.go`): it remembers each
  PR's last thread observation with a fingerprint of the PR's `updated_at`,
  requested reviewers and reviews list. While the fingerprint is unchanged
  and no thread is open, a poll costs one reviews-list request and reuses the
  memo; a resolve cannot have happened. With an open thread every poll reads
  the review comments, which is where `resolver` shows. The memo expires
  after 30 minutes and is dropped when AO changes the PR.

**A PR with no checks could not be merged.** AO's merge treats an empty
status rollup as passing only when asked (`allowNoChecks`, which the desktop
app sends) and when the provider's head-checks port confirms nothing has
started checking the head for at least 2 minutes. The Forgejo adapter did not
implement that port, so such a PR stayed blocked. Fix: `head_checks.go`
implements `HeadChecks`:

| Field | Source |
|---|---|
| `Statuses` | `GET .../commits/{sha}/status` `total_count`. Forgejo Actions posts a pending status per job as soon as a run is created. |
| `Suites`, `Started` | `GET .../actions/runs?head_sha={sha}&limit=1` `total_count`: a run that has not posted a status yet still blocks. A `404` (no runs API) counts no runs. |
| `Since` | `GET .../git/commits/{sha}` committer date: Forgejo records no push time. |

The guard itself is upstream's and unchanged: pending or failing checks,
any status or run on the head, a head younger than 2 minutes, or a merge
that does not ask (`ao pr merge` from the CLI) are still refused.

Tests: `observe/scm/observer_forgejo_threads_test.go`,
`adapters/scm/forgejo/threads_memo_test.go` and `head_checks_test.go`,
`service/pr/action_service_forgejo_test.go` (the real service guard with the
real adapter over `httptest`), and a routing test in
`daemon/forgejo_wiring_test.go`.

Live check, 2026-11-22, Forgejo 14.0.3 (CI simulated with commit statuses;
one repository workflow with no runner online):

| Scenario | AO result |
|---|---|
| Inline comment from a `COMMENT` review, resolved in the Forgejo UI, nothing else touched (PR `updated_at` unchanged) | Shown resolved 2m10s after the resolve. |
| No checks, head 30s old, `allowNoChecks` | `422 PR_PRECONDITIONS_UNMET`. |
| No checks, head older than 2 minutes, `allowNoChecks` | Merged. |
| No checks, without `allowNoChecks` (as the CLI) | `422`. |
| Pending status, then failing status, `allowNoChecks` | `422` both times. |
| Actions run waiting for a runner | `HeadChecks` = 1 run started, 1 pending status: blocks. |

### PR details (no-checks readiness in the app)

**The desktop app never offered Merge for a PR with no checks.** The
fix above made the daemon accept the merge, but the app only counts an
empty rollup as "no checks" once the PR's details have loaded
(`detailsObservedAt`; see `prHasNoChecks` in
`frontend/src/renderer/lib/pr-display.ts`). Only the GitHub adapter sent
details, so a Forgejo PR with no CI showed "Waiting for checks" for good, and
the on-demand `POST /api/v1/prs/{id}/details` failed with "forgejo sent none".
Fix: `observer_details.go` fills `SCMPRObservation.Details`:

| Field | Source |
|---|---|
| Description, labels, requested reviewers | The PR payload: `body`, `labels`, `requested_reviewers`, `requested_reviewers_teams` (each capped at 20, as on GitHub). |
| Commits | `GET .../pulls/{n}/commits?limit=50&verification=false&files=false`: Forgejo lists them newest first, so the first page is the newest 50, stored oldest first. `CommitCount` is `X-Total-Count`. |
| Conversation | `GET .../issues/{n}/comments` (top-level comments only; review comments are not listed), newest 50 kept. Migrated comments fall back to `original_author`. |

As on GitHub, details are read only when none are stored or the PR's
`updated_at` moved from the stored ones' (body, label and reviewer edits,
pushes and comments all move it), so an unchanged PR costs no extra requests.
A failed read keeps the PR's state and CI, leaves the stored details alone
and sets `DetailsPending` so the next poll retries.

Tests: `adapters/scm/forgejo/observer_details_test.go`. Not yet checked
against a live instance.

### Follow-ups

- CI logs: Forgejo 17 has `GET /repos/{o}/{r}/actions/jobs/{job_id}/logs`.
  The status `target_url` carries the job's index in its run, so map it via
  `/actions/runs/{run_id}/jobs` and fetch a real log tail instead of the
  status description.
- ~~Resolved conversations are noticed late~~: resolved, see "Resolved
  threads and no-checks merges".
- ~~A PR with no checks cannot be merged through AO~~: resolved, same
  section.
- A PR with no checks gets a Merge button but never counts as "ready to
  merge" for the session lifecycle and its notifications:
  `domain.MergeReadiness.ReadyToMerge` treats unknown CI as a blocker for
  every provider. Upstream behaviour, GitHub included.
- Unresolved human threads block AO's merge (`readyToMerge`), and AO cannot
  resolve them on Forgejo: a person resolves them in the UI first (AO now
  shows that within about 2 minutes).
- Phase 1's open question "unresolved count dropped to 0 after a rebase": not
  reproduced. The resolve path is now confirmed (above); an outdated thread is
  still the likely cause.

## Native reviewer

AO's native reviewer is told to read the PR with `gh pr view` and post its
review with `gh api .../pulls/{n}/reviews`, neither of which reaches Forgejo.
On a Forgejo PR it uses two fixed AO commands instead, which read the Forgejo
hosts and token from the environment the reviewer inherits from the daemon
and only call a listed host:

- `ao review view-forgejo <PR URL>` prints the PR's `baseRef`, `baseSha`,
  `headRef`, `headSha` and `mergeBase` (and title, author, body) as JSON; the
  reviewer diffs `mergeBase...<queued head>`.
- `ao review post-forgejo` reads `{"pr": "<PR URL>", "review": {...}}` on
  stdin, where the review is the same COMMENT JSON a GitHub reviewer sends
  (`path`/`line`/`side` comments), and prints the Forgejo review id for
  `ao review submit --review-id`. Only `"event": "COMMENT"` is accepted: the
  review is posted from the PR author's account.

When every PR in a review queue is on Forgejo, the prompt's step 1 command is
rewritten for the reviewer's harness (heredoc, printf pipe or base64 pipe) and
a note explains the two commands; a queue mixing GitHub and Forgejo PRs keeps
the GitHub commands and adds a note for the Forgejo ones. The review-done
notice finds the posted review (the adapter records review summaries as
`review:<id>`), links it, and counts its inline comments. The inline comments
reach the worker like any other review comments.

Files: `adapters/scm/forgejo/review_post.go` (`PullRequestRef`, `PostReview`,
`ViewPullRequest`), `cli/review_forgejo.go`, `review/prompt_forgejo.go`,
`ports/reviewer_forgejo.go` (the command names), `lifecycle/review_done_forgejo.go`,
`adapters/reviewer/opencodev2/forgejo.go`, with `*_forgejo_test.go` /
`review_post_test.go` tests.

Upstream touch points (each marked `// forgejo:`):

| File | Change |
|---|---|
| `cli/review.go` | Register `post-forgejo` and `view-forgejo`. |
| `review/prompt.go` | `reviewTexts` passes the step 1 examples through `forgejoReviewExamples`. |
| `ports/reviewer.go` | `ReviewPostCommandPattern` also matches `ao review post-forgejo`, so Claude Code's submit matcher and Kiro's allow regex accept it. |
| `lifecycle/review_done.go` | The posted review also matches a `review:<id>` summary. |
| `adapters/agent/claudecode/reviewer_policy.go` | Allow `Bash(ao review view-forgejo:*)`. |
| `adapters/reviewer/{copilot,kimchi,kilocode,opencode}` | Allow `post-forgejo` (and its printf pipe) and `view-forgejo`. |
| `adapters/reviewer/opencodev2/opencodev2.go` | Append the Forgejo allow rules, then deny shell syntax in `view-forgejo`. |
| `cli/hooks.go` | The reviewer's permission-deny message names `view-forgejo`. |
| `telemetrymeta/cli.go` | `post-forgejo` and `view-forgejo` are user-facing commands, like `post-github`. |

Kiro needs no change: its posting regex uses the shared pattern, and it has no
`gh pr view` either, so its Forgejo note says to diff
`origin/<target branch>...<head>` with git instead of naming `view-forgejo`.

The commands read `AO_FORGEJO_*` from the reviewer's environment, which is
the daemon's: terminal runtimes start from `os.Environ()` and Chat drivers
from `processenv.Merge` (only a project's own env drops `AO_*` keys, in
`agentlaunch.MergeEnv`). So the reviewer can post wherever the daemon can
observe.

Limits:

- The thread grouping (by path and line, as Forgejo's own conversation view
  does) means a later review pass that flags the same line as an earlier
  pass's comment joins that thread as a reply by the PR author, which AO does
  not forward to the worker. The review, its summary and the done notice's
  link and count still cover it. Splitting threads by review would leave the
  second part unresolvable from Forgejo's UI, which marks only the root.
- Codex filters variables whose names contain `TOKEN`, `KEY` or `SECRET` out
  of its shell by default (`shell_environment_policy`), so a Codex reviewer's
  `post-forgejo` may find no token (not tried). gh is unaffected because it
  keeps its token in its own config. Posting through the daemon would avoid
  this.

### Live test, 2026-12-04 (Forgejo 14.0.3)

Throwaway instance in Docker, `ao` built from the PR head, run with only
`AO_FORGEJO_HOSTS=http://localhost:3310` and `AO_FORGEJO_TOKEN` set, against
PR #1 (`app.txt`: line 2 changed, line 4 deleted, line 6 added).

| Scenario | Result |
|---|---|
| `view-forgejo <PR URL>` | `baseRef`/`baseSha`, `headRef`/`headSha` and `mergeBase` match the PR. |
| `post-forgejo`, the prompt's JSON with RIGHT line 2, LEFT line 4, RIGHT line 5 | Printed review id `1`. A `COMMENT` review from the PR author's own account, on the queued commit, body intact (apostrophe, backticks). Comments at `position` 2 (`+line TWO changed`), `original_position` 4 (`-line four`), `position` 5 (`+line six`). |
| The observer reads it back | Summary `review:1` (matched by the done notice), three threads with review id `1`, line 4 on side `LEFT`. |
| Second pass flagging line 2 again | Review `2` posted; its comment joined the line-2 thread as a reply (the first limit above). |
| `commit_id` older than the PR head (worker pushed meanwhile) | Accepted; the review and its comment stay on the older commit, as on GitHub. |
| Comment on line 99, or on a file not in the PR | Accepted by Forgejo (GitHub would answer 422), so the finding still posts. |

## Decisions

- Configuration is env-only (documented above).
- Conflicts are reported only after `mergeable=false` holds for 60 seconds
  on the same head (see "Conflict detection" for when it is observed).
- Plain HTTP only for loopback hosts, for the local Docker test instance.
