// Package forgejo observes Forgejo and Gitea pull requests for AO's SCM
// integrations, including Codeberg. It is fork-only (see FORK.md).
//
// It implements the provider-neutral scm.Provider interface using the
// Gitea-compatible REST API v1 (<base>/api/v1), which Forgejo and Gitea share.
//
// # Hosts
//
// The provider only talks to hosts in AO_FORGEJO_HOSTS plus codeberg.org (see
// domain.ForgejoHostEntriesFromEnv). A remote whose host is not listed is not
// parsed, and no request, with or without a token, is sent to it. Remotes are
// matched on hostname: the configured entry, not the remote's port, sets the
// API base, because a Forgejo server usually serves SSH on another port than
// its web UI. Plain http is accepted only for loopback hosts.
//
// # Authentication
//
// Requests carry "Authorization: token <t>". The default token comes from
// AO_FORGEJO_TOKEN, FORGEJO_TOKEN or GITEA_TOKEN and is sent to every listed
// host; AO_FORGEJO_HOST_TOKENS ("host=token,...") overrides it per host.
//
// # State mapping
//
//   - PR state: merged → merged; open + draft → draft; open → open;
//     otherwise closed. Draft is the "draft" field, or a WIP title prefix
//     ("WIP:", "[WIP]", "Draft:", "[Draft]") on servers without it.
//   - CI: from the commit's combined status.
//     | combined state            | domain.CIState |
//     |---------------------------|----------------|
//     | success, warning, skipped | passing        |
//     | failure, error            | failing        |
//     | pending                   | pending        |
//     | none / other              | unknown        |
//     Each status becomes a check (failure/error → failed, pending → queued).
//     Forgejo has no log API for statuses, so a failed check's LogTail is its
//     description and target URL.
//   - Review: each reviewer's latest standing review counts; dismissal or a
//     new review request clears it and a plain comment leaves it. Any
//     REQUEST_CHANGES → changes_requested; else any APPROVED → approved; else
//     pending requested reviewers → review_required; else none.
//   - Mergeability: not open → unknown; draft → blocked (draft). Forgejo's
//     mergeable flag is also false while its merge check runs, so false is
//     reported as unknown until it has held for 60s on the same head SHA,
//     then as conflicting. CommitChecksGuard's hash changes once that delay
//     has passed, so the observer re-fetches the PR on its next poll to
//     confirm the conflict. Otherwise mergeable unless CI failing, changes
//     requested or review required (blocked).
//
// # Discovery
//
// ListPRsByRepo lists every state sorted by last update and stops paging at
// the first PR older than the observer's cursor (Forgejo has no
// updated-after filter). Closed and merged PRs stay in the listing, so the
// observer's GitHub-only terminal reconciliation is not needed. A push to the
// base branch can make a PR conflict without changing its updated_at; the
// observer keeps its max-age refresh for Forgejo PRs absent from the
// listing (a marked fork change in observe/scm) so such conflicts are seen.
// The list and commit-status guards hash the response, because Forgejo sends
// no ETags on API JSON; Forgejo Actions' relative target_url links are made
// absolute against the instance's web root.
//
// # Requests
//
// The client bounds every request with a timeout and caps response sizes. It
// follows a redirect only to the same scheme and host, and a pagination
// Link: rel="next" only to the same scheme, host and API path, so a token is
// never sent elsewhere. A 429 becomes a RateLimitError carrying the
// Retry-After hint, which the observer uses for its per-provider cooldown.
package forgejo
