# Fork notes: Forgejo/Gitea support

This is a private fork of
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

No macOS runners: the fork does not ship macOS builds, and macOS minutes cost
10x on a private repo. The three macOS jobs inside `CI` cannot be switched off
from settings, so these lines differ from upstream, each marked `# forgejo:`
(`git grep "forgejo:" .github` lists them; re-check after every sync):

- `frontend.yml`: `mac-update-helper` and `mac-dmg-layout` are `if: false && ...`.
- `cli-e2e.yml`: the `native` matrix drops `macos-latest`.

`build-artifacts.yml` (upstream's manual release build) still lists macOS
targets and needs upstream's WorkOS variable; do not dispatch it on the fork.
Use `fork-release.yml` (next section).

Everything else runs as upstream runs it: `CI` (the `ci-ok` aggregate; lanes
picked by `scripts/ci-lanes.mjs` from the changed files), `gitleaks`,
`Public boundary`, and the path-filtered conformance and guard workflows.
Minutes: a push to `main` runs the full matrix, including Windows (2x) jobs;
PRs run only the lanes their files touch unless labelled `ci:full`.

After an upstream sync, check for new workflows with
`gh workflow list -R alexemilberg/agent-orchestrator-forgejo` and disable any
that only make sense upstream; new workflows start enabled.

## Releases

Upstream publishes from a private release conductor (signing, notarization,
update feeds; `frontend/docs/desktop-release.md`), which the fork does not
have. The fork releases with its own `.github/workflows/fork-release.yml`:

```bash
gh workflow run fork-release.yml -R alexemilberg/agent-orchestrator-forgejo \
  -f version=0.15.8-forgejo.1 [-f ref=main] [-f prerelease=true]
```

It builds Windows (`.exe`) and Linux (`.AppImage`, `.deb`, `.rpm`) from the
given ref, then creates the GitHub Release `v<version>` on this repository with
`SHA256SUMS` and generated notes. Pick versions as
`<upstream release>-forgejo.<n>`, from the latest upstream release merged in
(`gh release list -R OrchestratorInc/agent-orchestrator --exclude-pre-releases
-L 1`; `frontend/package.json` lags behind, the conductor stamps the real
version at build time). No macOS build.

- Unsigned: Windows SmartScreen warns on first install.
- Updater off: the build bakes `AO_FORK_BUILD=1`
  (`frontend/vite.main.config.ts`), and `frontend/src/main/fork-build.ts` plus
  the `forgejo:` guards in `auto-updater.ts` and `main.ts` stop every check,
  download and install. Otherwise the app would follow upstream's releases and
  replace itself with an upstream build. Settings shows "Updates are off in
  this fork build"; install new versions from Releases.
- No Sentry: `AO_PUBLISHED_BUILD` stays unset, so nothing goes to upstream's
  Sentry project.
- The repository is private, so only people with access can download releases.
- PRs that change `fork-release.yml` or `fork-build.ts` run the build without
  releasing.

## Windows test baseline

On Windows, upstream `main` (`5b87673`, 2026-12-01) already fails 404
top-level tests in 70 packages (`go test ./...` with Go 1.27.4; 669 `fail`
events counting subtests and package rows), mostly symlink privileges, tmux,
and Unix file modes. It was 387 tests in 64 packages at `8e95e16` and 367 in
71 at `45eace3`. None are in the SCM packages. Compare against that baseline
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

During one phase 2 full run Docker Desktop exited without a crash record
(its backend log just stops). It did not happen again in two later full
runs watched for it, so the cause is unknown. Check Docker after a full run.
