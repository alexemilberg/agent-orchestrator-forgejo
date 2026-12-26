//! GitHub, read with the user's own `gh` login. orc stores no token.
//!
//! Only `github.com`: `gh` would send an enterprise token to whatever host a
//! repository's remote names.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;
use url::Url;

use super::{
    Check, CheckStatus, Ci, Decision, Forge, ForgeError, MergeState, Mergeability, PullRequest,
    Reading, Repo, Review, State,
};
use crate::agent::find_on_path;

const HOST: &str = "github.com";
const TIMEOUT: Duration = Duration::from_secs(30);
/// `gh` processes running at once.
const MAX_RUNNING: usize = 4;
/// Pull requests read for one branch name.
const MAX_PER_BRANCH: &str = "20";
const FIELDS: &str = "additions,author,baseRefName,changedFiles,createdAt,deletions,\
headRefName,headRefOid,headRepositoryOwner,id,isCrossRepository,isDraft,mergeable,mergeStateStatus,\
number,reviewDecision,state,statusCheckRollup,title,updatedAt,url";

pub struct GitHub {
    running: Semaphore,
}

impl GitHub {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            running: Semaphore::new(MAX_RUNNING),
        }
    }

    async fn gh<T: DeserializeOwned>(&self, args: &[&str]) -> Result<T, ForgeError> {
        let _permit = self.running.acquire().await;
        let program = find_gh().ok_or_else(|| {
            ForgeError::NotInstalled(
                "Install the GitHub CLI (gh) and sign in with `gh auth login` to see pull requests."
                    .into(),
            )
        })?;
        let out = run(&program, args, None).await?;
        serde_json::from_slice(&out)
            .map_err(|e| ForgeError::Failed(format!("Could not read what gh answered: {e}")))
    }
}

impl Forge for GitHub {
    fn name(&self) -> &'static str {
        "GitHub"
    }

    fn repo(&self, host: &str, path: &str) -> Option<Repo> {
        // `ssh.github.com` is GitHub's SSH over the HTTPS port.
        if !matches!(host, HOST | "www.github.com" | "ssh.github.com") {
            return None;
        }
        valid_repo(path).then(|| Repo {
            host: HOST.into(),
            path: path.into(),
        })
    }

    fn pull_request_at(&self, url: &Url) -> Option<(Repo, u64)> {
        let mut parts = url.path_segments()?;
        let (owner, name) = (parts.next()?, parts.next()?);
        if parts.next()? != "pull" {
            return None;
        }
        let number = parts.next()?.parse().ok()?;
        let repo = self.repo(url.host_str()?, &format!("{owner}/{name}"))?;
        Some((repo, number))
    }

    fn pull_request<'a>(&'a self, repo: &'a Repo, number: u64) -> Reading<'a, PullRequest> {
        Box::pin(async move {
            let (number, slug) = (number.to_string(), slug(repo));
            let args = ["pr", "view", &number, "-R", &slug, "--json", FIELDS];
            let pr: GhPullRequest = self.gh(&args).await?;
            Ok(pr.into_pull_request(repo))
        })
    }

    fn default_branch<'a>(&'a self, repo: &'a Repo) -> Reading<'a, String> {
        Box::pin(async move {
            let answer: GhRepository = self
                .gh(&["repo", "view", &slug(repo), "--json", "defaultBranchRef"])
                .await?;
            // An empty repository has none.
            Ok(answer
                .default_branch_ref
                .map(|b| b.name)
                .unwrap_or_default())
        })
    }

    fn pull_requests_from<'a>(
        &'a self,
        repo: &'a Repo,
        branch: &'a str,
    ) -> Reading<'a, Vec<PullRequest>> {
        Box::pin(async move {
            // One argument, so a branch is never read as a flag.
            let head = format!("--head={branch}");
            let slug = slug(repo);
            let prs: Vec<GhPullRequest> = self
                .gh(&[
                    "pr",
                    "list",
                    "-R",
                    &slug,
                    &head,
                    "--state",
                    "all",
                    "--limit",
                    MAX_PER_BRANCH,
                    "--json",
                    FIELDS,
                ])
                .await?;
            Ok(prs
                .into_iter()
                .map(|pr| pr.into_pull_request(repo))
                .collect())
        })
    }
}

/// Whether `path` is an `owner/name` GitHub could have.
pub(crate) fn valid_repo(path: &str) -> bool {
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && !part.starts_with('-')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    path.split_once('/')
        .is_some_and(|(owner, name)| valid(owner) && valid(name))
}

/// A request to GitHub's REST API.
pub(crate) struct Api {
    pub method: &'static str,
    /// After `https://api.github.com/`, with its query.
    pub path: String,
    pub accept: &'static str,
    pub body: Option<Value>,
}

impl Api {
    pub fn get(path: &str) -> Self {
        Self {
            method: "GET",
            path: path.into(),
            accept: "application/vnd.github+json",
            body: None,
        }
    }

    pub fn send(method: &'static str, path: &str, body: Value) -> Self {
        Self {
            method,
            body: Some(body),
            ..Self::get(path)
        }
    }
}

/// Sends it with the user's `gh` login, and returns the answer's body.
pub(crate) async fn api(request: &Api) -> Result<Vec<u8>, ForgeError> {
    let program = find_gh().ok_or_else(|| ForgeError::NotInstalled("gh is missing.".into()))?;
    let accept = format!("Accept: {}", request.accept);
    let mut args = vec![
        "api",
        "--hostname",
        HOST,
        "--method",
        request.method,
        "-H",
        &accept,
    ];
    if request.body.is_some() {
        args.extend(["--input", "-"]);
    }
    args.push(&request.path);
    let body = request.body.as_ref().map(|b| b.to_string().into_bytes());
    run(&program, &args, body).await
}

/// Whether `gh` is there and has a login; asks GitHub nothing.
pub(crate) async fn signed_in() -> Result<(), ForgeError> {
    let program = find_gh().ok_or_else(|| ForgeError::NotInstalled("gh is missing.".into()))?;
    // Prints the token, which goes nowhere. It fails only when there is none.
    run(&program, &["auth", "token", "--hostname", HOST], None)
        .await
        .map(drop)
        .map_err(|_| ForgeError::NotSignedIn("Nobody is signed in.".into()))
}

fn slug(repo: &Repo) -> String {
    format!("{}/{}", repo.host, repo.path)
}

/// `gh` on `PATH`, else where its installers put it: an app started from the
/// macOS Dock does not get the shell's `PATH`.
fn find_gh() -> Option<PathBuf> {
    find_on_path("gh").or_else(|| {
        let installed: &[&str] = if cfg!(windows) {
            &["C:\\Program Files\\GitHub CLI\\gh.exe"]
        } else {
            &["/opt/homebrew/bin/gh", "/usr/local/bin/gh"]
        };
        installed.iter().map(PathBuf::from).find(|p| p.is_file())
    })
}

/// Runs `gh`, with `input` on its stdin.
async fn run(program: &Path, args: &[&str], input: Option<Vec<u8>>) -> Result<Vec<u8>, ForgeError> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env_remove(orc_acp::TOKEN_ENV)
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // As in `git`: no console window for each call.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = async {
        let mut child = cmd.spawn()?;
        if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin.write_all(&input).await?;
            // Dropped here, which ends the input.
        }
        child.wait_with_output().await
    };
    match tokio::time::timeout(TIMEOUT, output).await {
        Err(_) => Err(ForgeError::Failed("GitHub did not answer in time.".into())),
        Ok(Err(e)) => Err(ForgeError::Failed(format!("Could not run gh: {e}"))),
        Ok(Ok(out)) if out.status.success() => Ok(out.stdout),
        Ok(Ok(out)) => Err(failure(
            out.status.code(),
            &String::from_utf8_lossy(&out.stderr),
        )),
    }
}

/// What a failed `gh` meant. It exits with 4 when it needs a login.
fn failure(code: Option<i32>, stderr: &str) -> ForgeError {
    let stderr = stderr.trim();
    if code == Some(4) || stderr.contains("gh auth login") || stderr.contains("HTTP 401") {
        return ForgeError::NotSignedIn(
            "Sign in to GitHub with `gh auth login` to see pull requests.".into(),
        );
    }
    if stderr.contains("Could not resolve to a") || stderr.contains("HTTP 404") {
        return ForgeError::NotFound(
            "GitHub has no such pull request or repository, or your gh login cannot see it.".into(),
        );
    }
    let line = stderr.lines().next().unwrap_or("gh failed");
    ForgeError::Failed(format!("GitHub could not be read: {line}"))
}

#[derive(Debug, Deserialize)]
struct Login {
    #[serde(default)]
    login: String,
}

/// `gh repo view --json`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhRepository {
    default_branch_ref: Option<GhBranch>,
}

#[derive(Debug, Deserialize)]
struct GhBranch {
    name: String,
}

/// `gh pr view --json`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPullRequest {
    additions: u64,
    author: Option<Login>,
    base_ref_name: String,
    changed_files: u64,
    created_at: DateTime<Utc>,
    deletions: u64,
    head_ref_name: String,
    head_ref_oid: String,
    head_repository_owner: Option<Login>,
    id: String,
    is_cross_repository: bool,
    is_draft: bool,
    mergeable: String,
    merge_state_status: String,
    number: u64,
    review_decision: Option<String>,
    state: String,
    status_check_rollup: Option<Vec<GhCheck>>,
    title: String,
    updated_at: DateTime<Utc>,
    url: String,
}

/// A check run (`name`, `status`, `conclusion`), or a commit status
/// (`context`, `state`).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct GhCheck {
    name: Option<String>,
    workflow_name: Option<String>,
    status: Option<String>,
    conclusion: Option<String>,
    details_url: Option<String>,
    context: Option<String>,
    state: Option<String>,
    target_url: Option<String>,
    started_at: Option<String>,
}

impl GhCheck {
    fn status(&self) -> CheckStatus {
        let known = |value: &Option<String>| value.clone().unwrap_or_default();
        if let Some(state) = &self.state {
            return match state.as_str() {
                "SUCCESS" => CheckStatus::Passed,
                "FAILURE" | "ERROR" => CheckStatus::Failed,
                "PENDING" | "EXPECTED" => CheckStatus::InProgress,
                _ => CheckStatus::Unknown,
            };
        }
        match known(&self.status).as_str() {
            "COMPLETED" => match known(&self.conclusion).as_str() {
                "SUCCESS" => CheckStatus::Passed,
                "NEUTRAL" | "SKIPPED" => CheckStatus::Skipped,
                "CANCELLED" => CheckStatus::Cancelled,
                "FAILURE" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE" => {
                    CheckStatus::Failed
                }
                _ => CheckStatus::Unknown,
            },
            "IN_PROGRESS" => CheckStatus::InProgress,
            "" => CheckStatus::Unknown,
            _ => CheckStatus::Queued,
        }
    }
}

impl GhCheck {
    /// The Actions run it is part of. A workflow that runs on both `push` and
    /// `pull_request` has a run for each, with the same check names.
    fn run(&self) -> &str {
        let url = self.details_url.as_deref().unwrap_or("");
        url.split_once("/actions/runs/")
            .and_then(|(_, rest)| rest.split('/').next())
            .unwrap_or("")
    }

    /// Orders attempts at one check. An attempt still to finish is the latest,
    /// whatever its start time: a queued one has none.
    fn attempt(&self) -> (bool, &str) {
        let running = matches!(self.status(), CheckStatus::Queued | CheckStatus::InProgress);
        // ISO 8601 in UTC, so the text sorts by time.
        (running, self.started_at.as_deref().unwrap_or(""))
    }
}

/// One entry per check of each run: one that ran again is listed for each
/// attempt, and only the latest counts.
fn checks(rollup: Vec<GhCheck>) -> Vec<Check> {
    let mut at: HashMap<[String; 3], usize> = HashMap::new();
    let mut latest: Vec<GhCheck> = Vec::new();
    for check in rollup {
        let name = check.name.clone().or_else(|| check.context.clone());
        let key = [
            check.workflow_name.clone().unwrap_or_default(),
            check.run().to_string(),
            name.unwrap_or_default(),
        ];
        match at.get(&key) {
            Some(&i) if latest[i].attempt() > check.attempt() => {}
            Some(&i) => latest[i] = check,
            None => {
                at.insert(key, latest.len());
                latest.push(check);
            }
        }
    }
    latest
        .into_iter()
        .map(|check| Check {
            status: check.status(),
            name: check.name.or(check.context).unwrap_or_default(),
            url: check
                .details_url
                .or(check.target_url)
                .filter(|url| !url.is_empty()),
        })
        .collect()
}

impl GhPullRequest {
    fn into_pull_request(self, repo: &Repo) -> PullRequest {
        let state = match self.state.as_str() {
            "MERGED" => State::Merged,
            "CLOSED" => State::Closed,
            _ if self.is_draft => State::Draft,
            _ => State::Open,
        };
        let merge_state = match (self.mergeable.as_str(), self.merge_state_status.as_str()) {
            ("CONFLICTING", _) | (_, "DIRTY") => MergeState::Conflicting,
            (_, "BLOCKED") => MergeState::Blocked,
            (_, "UNSTABLE") => MergeState::Unstable,
            ("MERGEABLE", _) => MergeState::Mergeable,
            _ => MergeState::Unknown,
        };
        let source_owner = if self.is_cross_repository {
            self.head_repository_owner
                .map(|o| o.login)
                .unwrap_or_default()
        } else {
            repo.owner().to_string()
        };
        PullRequest {
            id: self.id,
            url: self.url,
            provider: "github".into(),
            host: repo.host.clone(),
            repo: repo.path.clone(),
            number: self.number,
            title: self.title,
            state,
            author: self.author.map(|a| a.login).unwrap_or_default(),
            source_branch: self.head_ref_name,
            source_owner,
            target_branch: self.base_ref_name,
            head_sha: self.head_ref_oid,
            additions: self.additions,
            deletions: self.deletions,
            changed_files: self.changed_files,
            ci: Ci::from_checks(checks(self.status_check_rollup.unwrap_or_default())),
            review: Review {
                decision: match self.review_decision.as_deref() {
                    Some("APPROVED") => Decision::Approved,
                    Some("CHANGES_REQUESTED") => Decision::ChangesRequested,
                    Some("REVIEW_REQUIRED") => Decision::ReviewRequired,
                    _ => Decision::None,
                },
            },
            mergeability: Mergeability { state: merge_state },
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::CiState;
    use super::*;
    use serde_json::{Value, json};

    fn repo() -> Repo {
        GitHub::new().repo("github.com", "acme/app").unwrap()
    }

    /// `gh pr view 7 --json …` for an open pull request, with `changes` over it.
    fn read(changes: Value) -> PullRequest {
        let mut pr = json!({
            "additions": 25, "deletions": 3, "changedFiles": 2,
            "author": { "id": "x", "is_bot": false, "login": "ada", "name": "Ada" },
            "baseRefName": "main", "headRefName": "orchestrator/app-1", "headRefOid": "abc123",
            "headRepositoryOwner": { "id": "x", "login": "acme" }, "id": "PR_7", "isCrossRepository": false,
            "createdAt": "2026-12-22T01:00:00Z", "updatedAt": "2026-12-22T01:43:54Z",
            "isDraft": false, "mergeable": "MERGEABLE", "mergeStateStatus": "CLEAN",
            "number": 7, "reviewDecision": "", "state": "OPEN", "statusCheckRollup": [],
            "title": "feat: parse", "url": "https://github.com/acme/app/pull/7",
        });
        for (key, value) in changes.as_object().unwrap() {
            pr[key] = value.clone();
        }
        serde_json::from_value::<GhPullRequest>(pr)
            .unwrap()
            .into_pull_request(&repo())
    }

    #[test]
    fn only_github_repositories_are_its_own() {
        let gh = GitHub::new();
        assert_eq!(gh.repo("ssh.github.com", "acme/app"), Some(repo()));
        for (host, path) in [
            ("gitlab.com", "acme/app"),
            ("github.com.evil.example", "acme/app"),
            ("github.com", "acme"),
            ("github.com", "acme/app/more"),
            ("github.com", "-R/app"),
            ("github.com", "acme/a b"),
        ] {
            assert_eq!(gh.repo(host, path), None, "{host} {path}");
        }
    }

    #[test]
    fn links_to_a_pull_request_and_its_tabs_are_understood() {
        let gh = GitHub::new();
        let at = |url: &str| gh.pull_request_at(&Url::parse(url).unwrap());
        for url in [
            "https://github.com/acme/app/pull/7",
            "https://github.com/acme/app/pull/7/files?w=1#diff",
        ] {
            assert_eq!(at(url), Some((repo(), 7)), "{url}");
        }
        for url in [
            "https://github.com/acme/app/issues/7",
            "https://github.com/acme/app/pull/new",
            "https://github.com/acme/app",
            "https://forgejo.example/acme/app/pull/7",
        ] {
            assert_eq!(at(url), None, "{url}");
        }
    }

    #[test]
    fn states_reviews_and_merges_are_read() {
        let pr = read(json!({}));
        assert_eq!(pr.state, State::Open);
        assert_eq!(pr.review.decision, Decision::None);
        assert_eq!(pr.mergeability.state, MergeState::Mergeable);
        assert_eq!(pr.ci.state, CiState::Unknown);
        assert_eq!(
            (pr.author.as_str(), pr.source_owner.as_str()),
            ("ada", "acme")
        );

        assert_eq!(read(json!({ "isDraft": true })).state, State::Draft);
        // A draft that was closed is closed.
        let closed = read(json!({ "isDraft": true, "state": "CLOSED" }));
        assert_eq!(closed.state, State::Closed);
        assert_eq!(read(json!({ "state": "MERGED" })).state, State::Merged);
        let pr = read(json!({
            "reviewDecision": "CHANGES_REQUESTED",
            "mergeable": "CONFLICTING", "mergeStateStatus": "DIRTY",
        }));
        assert_eq!(pr.review.decision, Decision::ChangesRequested);
        assert_eq!(pr.mergeability.state, MergeState::Conflicting);
        // The author's account and fork are gone.
        let gone =
            json!({ "author": null, "isCrossRepository": true, "headRepositoryOwner": null });
        assert_eq!(read(gone).source_owner, "");
    }

    #[test]
    fn a_rerun_check_counts_once() {
        let run = |name: &str, conclusion: &str, at: &str| {
            json!({ "__typename": "CheckRun", "name": name, "workflowName": "CI",
                "status": "COMPLETED", "conclusion": conclusion, "startedAt": at,
                "detailsUrl": "https://github.com/run" })
        };
        let pr = read(json!({ "statusCheckRollup": [
            run("test", "SUCCESS", "2026-12-22T02:00:00Z"),
            run("test", "FAILURE", "2026-12-22T01:00:00Z"),
            run("lint", "SKIPPED", "2026-12-22T01:00:00Z"),
            { "__typename": "StatusContext", "context": "deploy", "state": "SUCCESS",
              "targetUrl": "", "startedAt": "2026-12-22T01:00:00Z" },
        ] }));
        assert_eq!(pr.ci.state, CiState::Passing);
        let names: Vec<_> = pr.ci.checks.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["test", "lint", "deploy"]);
        assert_eq!(pr.ci.checks[2].url, None);
    }

    #[test]
    fn runs_for_different_events_all_count() {
        let run = |id: u32, conclusion: &str, at: &str| {
            json!({ "name": "test", "workflowName": "CI", "status": "COMPLETED",
                "conclusion": conclusion, "startedAt": at,
                "detailsUrl": format!("https://github.com/acme/app/actions/runs/{id}/job/{id}9") })
        };
        // The push run failed; the pull_request run, started later, passed.
        let pr = read(json!({ "statusCheckRollup": [
            run(1, "FAILURE", "2026-12-22T01:00:00Z"),
            run(2, "SUCCESS", "2026-12-22T01:00:01Z"),
        ] }));
        assert_eq!(pr.ci.state, CiState::Failing);
        assert_eq!(pr.ci.checks.len(), 2);
        // Run 1 is queued again, not started yet.
        for start in [Value::Null, json!("0001-01-01T00:00:00Z")] {
            let again = json!({ "name": "test", "workflowName": "CI", "status": "QUEUED",
                "conclusion": "", "startedAt": start,
                "detailsUrl": "https://github.com/acme/app/actions/runs/1/job/20" });
            let failed = run(1, "FAILURE", "2026-12-22T01:00:00Z");
            for rollup in [json!([again, failed]), json!([failed, again])] {
                let pr = read(json!({ "statusCheckRollup": rollup }));
                assert_eq!(pr.ci.state, CiState::Pending, "{start}");
            }
        }
    }

    #[test]
    fn failures_say_what_to_do() {
        let code = |code, stderr| failure(Some(code), stderr).code();
        assert_eq!(code(4, ""), "FORGE_NOT_SIGNED_IN");
        assert_eq!(
            code(
                1,
                "GraphQL: Could not resolve to a PullRequest with the number of 9."
            ),
            "PR_NOT_FOUND"
        );
        assert_eq!(
            code(1, "error connecting to api.github.com"),
            "FORGE_FAILED"
        );
    }
}
