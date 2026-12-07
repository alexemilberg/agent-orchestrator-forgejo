# Fork notes: Forgejo/Gitea support

This is a public fork (public since 2026-12-02) of
[OrchestratorInc/agent-orchestrator](https://github.com/OrchestratorInc/agent-orchestrator)
that adds native Forgejo/Gitea support (including Codeberg). The plan lives in
[`docs/forgejo/PLAN.md`](docs/forgejo/PLAN.md).

## Branches and remotes

- `upstream` is OrchestratorInc/agent-orchestrator; `origin` is this fork.
- `upstream-main` mirrors `upstream/main` and never carries fork commits; it
  only fast-forwards. (Not named `upstream`: that is the remote's name, and
  git would find the name ambiguous.)
- `main` is the fork's own branch: upstream plus the Forgejo work. Feature
  branches (`forgejo/*`) are merged into it through pull requests in this
  fork. Phases 1 to 3 (`forgejo/phase-1` to `forgejo/phase-3`, each branched
  from the previous one) predate this layout; they were merged into `main`
  on 2026-11-30, together with `upstream-main` at upstream 45eace3.
- Upstream contributions branch from `upstream-main`, never from `main`, so
  they carry no fork commits.

Sync with upstream:

```bash
git fetch upstream
git switch upstream-main && git merge --ff-only upstream/main && git push origin upstream-main
git switch main && git merge upstream-main && git push origin main
git grep -n "forgejo:"   # every upstream touch point, check each after a merge
```

Merge, don't rebase: `main` is shared, and rebasing it would need a force
push. GitHub's "Sync fork" button does not help here, because upstream has
no branch named `upstream-main`, so the sync is run by hand.

## Hygiene rules

- New code goes in new files (`adapters/scm/forgejo/`, `domain/forgejo_hosts.go`,
  `daemon/forgejo_wiring.go`, `*_forgejo_test.go`).
- In upstream files, change only provider-selection lines and mark each change
  with a `// forgejo:` comment so `git grep "forgejo:"` lists all of them.
- Forgejo configuration is read from the environment inside Forgejo files, not
  threaded through upstream structs or daemon function signatures.
- Tests for upstream files go in new `*_forgejo_test.go` files; upstream test
  files stay untouched.
- Upstreaming: AO's `CONTRIBUTING.md` requires core-team approval for feature
  work. Open a feature request with the plan before any upstream PR.

## GitHub Actions

**Archived (2026-12-07): only `Rust port` (`rust.yml`) and `gitleaks`
(`gitleaks.yml`, the repository-wide secret scan, restored the same day)
run.** Every other workflow, `CI`, `Fork release` and `Public boundary`
included, was moved unchanged to `.github/workflows-archive/`, where GitHub
does not look, so GitHub no longer lists them (their old runs were kept).
Nothing checks Go, Electron or other non-Rust changes in CI any more,
and nothing releases the Go/Electron app (see "Releases"); run those checks
locally. To bring a workflow back, `git mv` it to `.github/workflows/`
(and `gh workflow enable` it if GitHub still lists it as disabled).

Upstream syncs and the archive:

- Git's rename detection carries upstream edits to an archived workflow into
  its file under `workflows-archive/`. A conflict there (a big upstream
  rewrite) is resolved by taking upstream's version into the archive file.
- A workflow upstream adds lands in `.github/workflows/` and runs. After each
  sync, `git ls-files .github/workflows` should list only `gitleaks.yml` and `rust.yml`; move
  anything else to the archive in the merge commit, before pushing `main`.
- Tests that read workflow files (`frontend/release-workflows*.test.ts`,
  `scripts/ci-lanes.test.mjs`, `scripts/ci-sharding.test.mjs`) read them from
  `workflows-archive/`; those lines are marked `forgejo:`.

The rest of this section describes the setup before the archive, for when a
workflow is restored.

Actions are enabled on this repository (since 2026-12-01). Workflows that only
make sense upstream are switched off in the repository instead of edited
(`gh workflow disable <file> -R alexemilberg/agent-orchestrator-forgejo`), so
they never conflict with upstream syncs:

| Workflow | Why it is off here |
| --- | --- |
| `release-latest-guard.yml` | Hourly cron checking upstream releases. Its `!repository.fork` guard does not fire: this repo is a private copy, not a GitHub fork. |
| `contributor-project.yml` | 15-minute cron syncing upstream's contributor Project; needs upstream's App secret. |
| `pr-review-leaderboard.yml` | Posts upstream review stats on every new PR. |
| `deploy-docs.yml` | Publishes docs to upstream's GitHub Pages site. |
| `harness-release-feeds.yml` | Daily live check of harness release feeds (upstream maintenance). |
| `linux-arm64-host.yml` | Release packaging on arm64 runners; runs on most backend PRs. |
| `mac-update-e2e.yml` | macOS runner (manual or `workflow_call` only); no macOS CI on the fork. |

No macOS runners: the fork does not ship macOS builds. (They were turned off
while the repo was private, when macOS minutes cost 10x; on a public repo
standard runners are free, so re-enabling them only costs CI time.) The three
macOS jobs inside `CI` cannot be switched off
from settings, so these lines differ from upstream, each marked `# forgejo:`
(`git grep "forgejo:" .github` lists them; re-check after every sync):

- `frontend.yml`: `mac-update-helper` and `mac-dmg-layout` are `if: false && ...`.
- `cli-e2e.yml`: the `native` matrix drops `macos-latest`.
- `ci.yml`: `paths-ignore` for `rust/**` and `.github/workflows/rust.yml` on
  both triggers, so a change only to the Rust port does not start `CI` (see
  "Rust port" below).

`build-artifacts.yml` (upstream's manual release build) still lists macOS
targets and needs upstream's WorkOS variable; do not dispatch it on the fork.
Use `fork-release.yml` (next section).

Everything else runs as upstream runs it: `CI` (the `ci-ok` aggregate; lanes
picked by `scripts/ci-lanes.mjs` from the changed files), `gitleaks`,
`Public boundary`, and the path-filtered conformance and guard workflows.
A push to `main` runs the full matrix (Linux and Windows); PRs run only the
lanes their files touch unless labelled `ci:full`. Standard runners are free
on a public repo.

After an upstream sync, check for new workflows with
`gh workflow list -R alexemilberg/agent-orchestrator-forgejo` and disable any
that only make sense upstream; new workflows start enabled.

## Releases

Upstream publishes from a private release conductor (signing, notarization,
update feeds; `frontend/docs/desktop-release.md`), which the fork does not
have. The fork releases with its own `.github/workflows/fork-release.yml`.

Archived with the rest of the old CI (2026-12-07): `fork-release.yml` and
`ci.yml` are in `.github/workflows-archive/`, so merges to `main` release
nothing. Restoring `fork-release.yml` alone allows a manual run again;
automatic releases also need `ci.yml`, whose `CI` runs trigger them. The
description below is how it works once both are restored.

Every merge to `main` releases automatically: when `CI` passes for the push
to `main`, the workflow builds that commit and publishes the next version.
It skips a commit that already has a release (a CI rerun), and runs one
release at a time (a newer waiting release replaces an older waiting one).
Set the repository variable `FORK_AUTO_RELEASE=off` to pause automatic
releases (`gh variable set FORK_AUTO_RELEASE -b off -R
alexemilberg/agent-orchestrator-forgejo`; delete it to resume). A failed CI
run releases nothing; fix `main` and the next green push releases.

To release by hand (a test pre-release, another ref, or a chosen version):

```bash
gh workflow run fork-release.yml -R alexemilberg/agent-orchestrator-forgejo \
  [-f version=0.15.8-forgejo.1] [-f ref=main] [-f prerelease=true]
```

It builds Windows (`.exe`) and Linux (`.AppImage`, `.deb`, `.rpm`) from the
given ref, then creates the GitHub Release `v<version>` on this repository with
`SHA256SUMS` and generated notes. Versions are
`<upstream release>-forgejo.<n>`. Without a `version`, the workflow picks
the next one: the latest upstream stable release (`gh release list -R
OrchestratorInc/agent-orchestrator --exclude-pre-releases -L 1`) and one past
this repository's highest `-forgejo.<n>` tag for it. It cannot tell whether
that upstream release is merged into `main` yet (upstream tags its releases
off `main`; `frontend/package.json` lags behind, the conductor stamps the real
version at build time), so sync upstream soon after an upstream release, or
pass a `version` by hand. No macOS build.

- Updates: installed apps update themselves from this repository. The build
  bakes `AO_RELEASE_REPO` (this repo) into `app-update.yml`, and the `feeds`
  job runs upstream's `frontend/scripts/feed.mjs` to publish `latest.yml`
  (Windows), `latest-linux.yml` (AppImage) and the Windows blockmaps with each
  release. Clients follow GitHub's "Latest" release on the stable channel, so:
  - publish normal releases; a `prerelease=true` run is a test build that no
    client is offered;
  - keep versions increasing in semver order (`0.15.8-forgejo.2` >
    `0.15.8-forgejo.1`, and `0.15.9-forgejo.1` > both);
  - the nightly channel has no fork feed: keep fork builds on stable;
  - `.deb` and `.rpm` installs are not auto-updated (as upstream): reinstall.
- Version floor: `AO_FORK_BUILD=1` (baked by `frontend/vite.main.config.ts`,
  read by `frontend/src/main/fork-build.ts`) makes the app skip upstream's
  `desktop-version-floor.json`, which would otherwise call a fork build
  unsupported and send the user to upstream's downloads.
- Unsigned: Windows SmartScreen warns on first install. The updater accepts
  unsigned updates because `app-update.yml` names no `publisherName`.
- No Sentry: `AO_PUBLISHED_BUILD` stays unset, so nothing goes to upstream's
  Sentry project.
- Upstream's `release-workflows.test.ts` forbids workflows that publish; it
  exempts `fork-release.yml` by name, and `release-workflows.forgejo.test.ts`
  pins that workflow's narrower shape instead.
- PRs that change `fork-release.yml`, `fork-build.ts`, `feed.mjs` or
  `blockmap.mjs` run the build and the feed generation without releasing;
  the run summary shows the version a release from `main` would get.
- The automatic trigger is `workflow_run` on `CI`, which GitHub reads only
  from the default branch's copy of the workflow: a change to it takes effect
  once merged.

Still pointing at upstream (not used by the desktop updater): `ao start`
downloads the desktop app from upstream (`backend/internal/cli/start.go`
`releaseRepo`), and the self-hosted host updater fetches upstream's install
script (`backend/internal/hostupdate/hostupdate.go`). Install fork builds from
this repository's Releases instead.

## Rust port (experimental)

`rust/` holds a fork-only, phase-by-phase port of the daemon to Rust and a
slim Electron app for it (`rust/desktop`). See [`rust/README.md`](rust/README.md)
for the phases, how to run it and where it keeps state (`~/.ao/rust`, apart
from the Go daemon's). Apart from the `paths-ignore` lines in `ci.yml` it
touches no upstream file, so it does not conflict with upstream syncs.

Its CI is the fork-only `.github/workflows/rust.yml`, which runs only when
`rust/` (or the shared `frontend/src/styles/tokens.css`) changes; it is not
part of `ci-ok`. A pull request or push that changes only `rust/**` and
`rust.yml` does not start `CI` at all (`paths-ignore`), so it waits on no
Go or Electron lanes. Because `fork-release.yml` runs after `CI` on `main`, a
Rust-only merge also releases nothing. A change that also touches anything
else runs `CI` (and, on `main`, the release) as usual. Keep Rust PRs inside
`rust/` to stay on the fast path; their docs belong in `rust/README.md`.

- "Anything else" includes docs: a merge that also edits `FORK.md` or
  `AGENTS.md` runs the full `CI` on `main` (a workflow or docs change picks
  every lane) and then a fork release. Cancel that release run if it is not
  wanted.
- Retargeting a Rust-only PR to `main` (for instance to merge a stack at
  once) makes `CI retarget` (upstream's `ci-retarget.yml`) fail at
  `test -n "$id"`: it re-runs the PR's last `CI` run, and a Rust-only PR has
  none. The failure is harmless; nothing else depends on it.

## Working on Windows

For agents and people working on the fork from a Windows machine:

- Node from fnm is not on Git Bash's `PATH`. Run `node`, `npm` and `npx`
  from PowerShell after
  `fnm env --use-on-cd --shell powershell | Out-String | Invoke-Expression`.
- PowerShell's default execution policy blocks `npm.ps1` and `npx.ps1`: call
  `npm.cmd` and `npx.cmd`, or run
  `Set-ExecutionPolicy -Scope CurrentUser RemoteSigned` once.
- Python may not be installed; write helper scripts in Node instead (Node 24
  and newer include `node:sqlite`).
- Go tooling often rewrites `go.work.sum` as a side effect. Leave it out of
  commits unless the change to it is the point.
- Run Go tests from Git Bash (see the baseline below).

## Windows test baseline

On Windows, upstream `main` (`60294cf`, 2026-12-03) already fails 365
top-level tests in 71 packages (`go test ./...` with Go 1.27.4; 586 `fail`
events counting subtests and package rows), mostly symlink privileges, tmux,
and Unix file modes. It was 365 tests in 70 packages (585 events) at
`8d63511`, 404 tests (669 events) at `5b87673`, 387 tests in
64 packages at `8e95e16` and 367 in 71 at `45eace3`; most of the swing is how
many `codexappserver` tests report before its mid-run panic (below). None are
in the SCM packages. Compare against that baseline
instead of expecting a fully green run on Windows; the SCM packages
(`adapters/scm/...`, `observe/scm`, `service/review`, `config`) pass.

Two things make the Windows baseline noisy:

- Run tests from Git Bash, as the baseline was. Started from `cmd.exe` or
  PowerShell, about 20 more tests fail (install scripts, shell environment,
  tmux) because they find a different shell environment.
- Some failures are hidden or order-dependent. `codexappserver` panics
  mid-run (`Fail in goroutine after TestResumeFailureDoesNotFallBackToStart
  has completed`), so how many of its tests report before the panic changes
  from run to run; the ones that never report still fail when run alone.
  `httpd/controllers` `TestBridgeStatusConcurrentSecurePairing` passes in a
  full run and fails alone. Both fail the same way on upstream `main`. When a
  test looks newly broken, rerun it on a clean `upstream-main` worktree.

`golangci-lint` on Windows also flags every CRLF-checked-out file for
`goimports`, fork files included (3,403 such findings on upstream `5b87673`,
plus 68 from other linters); check a changed file with its CRs stripped
instead (`tr -d '\r' < file.go | gofmt -l`). Use `git ls-files --eol` to see
a file's checkout line endings: Git Bash's `grep $'\r'` does not find CRs.

Compare failures by name, not by count: run `go test -json -count=1 ./...`
on both branches from two temporary worktrees, one after the other, and diff
the `(package, test)` pairs of `"Action":"fail"` events. On 2026-11-22
(`main` 8e95e16 vs `forgejo/phase-2` c94bc07) 513 failures were shared; the
46 only on phase-2 were all `codexappserver` (hidden on `main`'s run by the
mid-package panic above) plus `TestBridgeStatusConcurrentSecurePairing`, and
the 3 only on `main` were telemetry/cli flakes. Rerun alone, each behaved the
same on both branches.

After merging phases 1 to 3 and `upstream-main` (45eace3) into `main`
(2026-11-30), the same comparison against `upstream-main` gave 513 shared
failures (364 top-level), 1 only on `main` (`filesnapshot`
`TestDetachedStoreCreatedOnceUnderConcurrentTurns`) and 90 only on
`upstream-main` (`codexappserver`, plus one `stakpak` test). Rerun alone, the
`filesnapshot` and `stakpak` tests pass on both, and the `codexappserver`
tests fail the same way on both.

Before merging `upstream-main` at 5b87673 into `main` (2026-12-01, #5), the
merged tree and `upstream-main` shared all 669 failures. The 5 only on the
merged tree were `codexappserver` tests that reported before the panic, and
they fail the same way on both when run alone. Of the 40 top-level failures
new since 45eace3, 39 are `codexappserver` tests the panic hid at 45eace3, and
one is a new upstream test, `persistenthost`
`TestConnectOrStartPlacesAttachTheirErrorID`: on Windows the missing-workdir
spawn error gets ID 1211000300, not 1211000307. Upstream fixed 3 (`devices`
`TestEndedSessionsAreReapedInTheBackground` and two `sessionimport` Memcode
tests). golangci-lint differed only by `goimports` CRLF findings on the 46
fork-only Forgejo files, and the frontend `typecheck` and `typecheck:e2e`
passed.

Before merging `upstream-main` at 8d63511 into `main` (2026-12-02), the
merged tree and `upstream-main` shared 584 of their failures. Only on the
merged tree were two `stakpak` tests (`TestAuthStatusHonoursWithheldKeys`,
`TestResolveNativeSessionIDMatchesWorktreeAndLaunchTime`), and only on
`upstream-main` was `cli` `TestTelemetryOptedOutFailsClosed`; the `stakpak`
tests pass alone on both. `codexappserver` reported 19 failures on both before
its panic. The merge needed one follow-up: upstream added
`SCMReviewThreadObservation.Side`, which the Forgejo adapter now sets to
`LEFT` for comments on deleted lines.

Before merging `upstream-main` at 60294cf into `main` (2026-12-03), the
merged tree and `upstream-main` shared 585 of their 586 failures. Only on the
merged tree was `stakpak` `TestLaunchCommandPassesSystemPromptFileAndModel`,
which passes alone on both. Only on `upstream-main` was `cli`
`TestTelemetryOptedOutFailsClosed`, which fails there every time and passes on
the fork because of its `// forgejo:` Windows fix in `serve_test.go`.
`codexappserver` reported 18 failures on both before its panic. The merge
needed no follow-up.

During one phase 2 full run Docker Desktop exited without a crash record
(its backend log just stops). It did not happen again in two later full
runs watched for it, so the cause is unknown. Check Docker after a full run.
