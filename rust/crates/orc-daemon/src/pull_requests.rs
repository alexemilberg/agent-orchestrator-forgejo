//! The pull requests attached to a chat:
//!
//! - `GET /api/v1/sessions/{id}/pr[?refresh=true]`: the attached ones as last
//!   read. `refresh` first asks their hosts, and attaches the ones opened from
//!   the chat's branch.
//! - `POST /api/v1/sessions/{id}/pr` `{pr}`: attaches one by its link, its
//!   number (`#12`, in the chat's own repository) or `owner/name#12`.
//! - `DELETE /api/v1/sessions/{id}/pr?url=`: detaches one; it is not attached
//!   by its branch again.
//!
//! orc only reads from the hosts ([`crate::forge`]), and only when a client
//! asks: nothing polls in the background.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State as AppState};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use orc_store::Store;
use orc_store::pull_requests::{self as store, AttachedPullRequest, source};
use orc_store::sessions::{self, SessionRecord};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::task::JoinSet;
use url::Url;

use crate::envelope::ApiError;
use crate::forge::{self, Forge, ForgeError, PullRequest, Repo, State};
use crate::git;

pub struct PullRequests {
    store: Store,
    forges: Vec<Arc<dyn Forge>>,
    /// Default branches by host and repository, asked for once.
    defaults: Mutex<HashMap<(String, String), String>>,
}

/// A repository and the host that serves it.
type Hosted = (Arc<dyn Forge>, Repo);

#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct AttachInput {
    #[serde(default)]
    pub pr: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct DetachQuery {
    #[serde(default)]
    pub url: String,
}

fn internal(e: anyhow::Error) -> ApiError {
    ApiError::internal_cause(
        "SESSION_STORE_FAILED",
        "Failed to read or write the session",
        &e,
    )
}

fn forge_failed(e: ForgeError) -> ApiError {
    let (code, message) = (e.code(), e.message().to_string());
    match e {
        ForgeError::NotFound(_) => ApiError::not_found(code, message),
        ForgeError::NotInstalled(_) | ForgeError::NotSignedIn(_) => {
            ApiError::conflict(code, message)
        }
        ForgeError::Failed(_) => {
            ApiError::new(StatusCode::BAD_GATEWAY, "bad_gateway", code, message)
        }
    }
}

fn to_row(pr: &PullRequest, source: &str) -> Result<AttachedPullRequest, ApiError> {
    Ok(AttachedPullRequest {
        url: pr.url.clone(),
        provider: pr.provider.clone(),
        source: source.to_string(),
        summary: serde_json::to_string(pr).map_err(|e| internal(e.into()))?,
        observed_at: Utc::now(),
    })
}

/// The row's link as this chat already has it. A renamed repository gives a
/// pull request a new link, but it is the same one, also if it was detached.
fn keep_link(
    conn: &rusqlite::Connection,
    session_id: &str,
    pr_id: &str,
    row: &mut AttachedPullRequest,
) -> anyhow::Result<()> {
    if pr_id.is_empty() {
        return Ok(());
    }
    let earlier = store::known(conn, session_id)?
        .into_iter()
        .find(|(_, summary)| parse_summary(summary).is_some_and(|pr| pr.id == pr_id));
    if let Some((url, _)) = earlier {
        row.url = url;
    }
    Ok(())
}

fn parse_summary(summary: &str) -> Option<PullRequest> {
    serde_json::from_str(summary).ok()
}

/// Adds what the Go daemon's `SessionPRSummary` requires and orc does not
/// read from the host, empty.
fn fill_in(pr: &mut Value) {
    let failing: Vec<Value> = pr["ci"]["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["status"] == "failed" || c["status"] == "cancelled")
        .map(|c| {
            let mut check = c.clone();
            check["conclusion"] = c["status"].clone();
            check
        })
        .collect();
    pr["ci"]["failingChecks"] = json!(failing);
    pr["ci"]["autoInjectCI"] = json!(false);
    pr["review"]["hasUnresolvedHumanComments"] = json!(false);
    pr["review"]["unresolvedBy"] = json!([]);
    pr["mergeability"]["reasons"] = json!([]);
    pr["mergeability"]["prUrl"] = pr["url"].clone();
    for list in ["labels", "requestedReviewers", "commits"] {
        pr[list] = json!([]);
    }
    pr["commitCount"] = json!(0);
}

/// How the user named a pull request.
#[derive(Debug, PartialEq, Eq)]
enum Named<'a> {
    Link(Url),
    /// `#12`, or `owner/name#12` with the path.
    Number(Option<&'a str>, u64),
}

fn parse_named(input: &str) -> Option<Named<'_>> {
    let input = input.trim();
    if let Ok(url) = Url::parse(input)
        && matches!(url.scheme(), "https" | "http")
    {
        return Some(Named::Link(url));
    }
    let (path, number) = input.split_once('#').unwrap_or(("", input));
    let number = number.parse().ok().filter(|n| *n > 0)?;
    Some(Named::Number((!path.is_empty()).then_some(path), number))
}

/// Whether a pull request from a branch named like the chat's is the chat's.
/// The branch must be in one of the chat's own remotes, not a stranger's
/// fork. Branch names come back after an old chat is gone, so a finished pull
/// request counts only when it was opened during this chat.
fn is_from_chat(pr: &PullRequest, owners: &[String], chat_started: DateTime<Utc>) -> bool {
    owners
        .iter()
        .any(|o| o.eq_ignore_ascii_case(&pr.source_owner))
        && (matches!(pr.state, State::Open | State::Draft) || pr.created_at >= chat_started)
}

impl PullRequests {
    pub fn new(store: Store) -> Self {
        Self::with_forges(store, forge::all())
    }

    fn with_forges(store: Store, forges: Vec<Arc<dyn Forge>>) -> Self {
        Self {
            store,
            forges,
            defaults: Mutex::default(),
        }
    }

    async fn session(&self, id: &str) -> Result<SessionRecord, ApiError> {
        let id = id.to_string();
        self.store
            .read(move |c| sessions::get(c, &id))
            .await
            .map_err(internal)?
            .ok_or_else(|| ApiError::not_found("SESSION_NOT_FOUND", "Unknown session"))
    }

    async fn attached(&self, id: &str) -> Result<Vec<AttachedPullRequest>, ApiError> {
        let id = id.to_string();
        self.store
            .read(move |c| store::list(c, &id))
            .await
            .map_err(internal)
    }

    /// `ListSessionPRsResponse`, with what went wrong while asking the hosts.
    async fn view(&self, id: &str, problem: Option<ForgeError>) -> Result<Value, ApiError> {
        let prs: Vec<Value> = self
            .attached(id)
            .await?
            .into_iter()
            .filter_map(|row| {
                let mut pr: Value = serde_json::from_str(&row.summary).ok()?;
                // A renamed repository's link changes; the row keeps the first.
                pr["url"] = json!(row.url);
                fill_in(&mut pr);
                pr["source"] = json!(row.source);
                pr["observedAt"] = json!(row.observed_at);
                Some(pr)
            })
            .collect();
        let mut body = json!({ "sessionId": id, "prs": prs, "linkedPrs": [] });
        if let Some(e) = problem {
            body["problem"] = json!({ "code": e.code(), "message": e.message() });
        }
        Ok(body)
    }

    pub async fn list(&self, id: &str, refresh: bool) -> Result<Value, ApiError> {
        let session = self.session(id).await?;
        let problem = if refresh {
            self.refresh(&session).await?
        } else {
            None
        };
        self.view(id, problem).await
    }

    /// The chat's folder, and whether it is its own: once the worktree is
    /// cleaned up, the project's repository still knows the remotes.
    async fn folder(&self, session: &SessionRecord) -> Result<Option<(PathBuf, bool)>, ApiError> {
        let own = PathBuf::from(&session.workspace_path);
        if !own.as_os_str().is_empty() && own.join(".git").exists() {
            return Ok(Some((own, true)));
        }
        if session.project_id.is_empty() {
            return Ok(None);
        }
        let project = self
            .store
            .get_project(&session.project_id)
            .await
            .map_err(internal)?;
        Ok(project.map(|p| (PathBuf::from(p.path), false)))
    }

    /// The repositories behind the folder's remotes, `origin` first.
    async fn repos(&self, dir: &Path) -> Vec<Hosted> {
        let remotes = git::output(dir, &["remote", "-v"])
            .await
            .unwrap_or_default();
        let mut lines: Vec<&str> = remotes.lines().collect();
        lines.sort_by_key(|line| !line.starts_with("origin\t"));
        let mut repos: Vec<Hosted> = Vec::new();
        for line in lines {
            let remote = line.split_once('\t').map_or("", |(_, rest)| rest);
            let remote = remote.rsplit_once(" (").map_or(remote, |(url, _)| url);
            let Some((host, path)) = forge::parse_remote(remote) else {
                continue;
            };
            let found = self
                .forges
                .iter()
                .find_map(|f| f.repo(&host, &path).map(|repo| (f.clone(), repo)));
            if let Some(found) = found
                && !repos.iter().any(|(_, repo)| *repo == found.1)
            {
                repos.push(found);
            }
        }
        repos
    }

    /// Asks the hosts about the attached pull requests and for new ones from
    /// the chat's branch. A host that cannot be read is not an error: what was
    /// known stays, and the first problem is returned.
    async fn refresh(&self, session: &SessionRecord) -> Result<Option<ForgeError>, ApiError> {
        let mut problem = None;
        let mut found: Vec<PullRequest> = Vec::new();
        if let Some((dir, own)) = self.folder(session).await? {
            let repos = self.repos(&dir).await;
            let owners: Vec<String> = repos.iter().map(|(_, r)| r.owner().to_string()).collect();
            let branches = if repos.is_empty() {
                Vec::new()
            } else {
                let (branches, failed) = self.branches(session, &dir, own, &repos).await;
                problem = failed;
                branches
            };
            let mut searches = JoinSet::new();
            for (forge, repo) in &repos {
                for branch in &branches {
                    let (forge, repo, branch) = (forge.clone(), repo.clone(), branch.clone());
                    searches.spawn(async move { forge.pull_requests_from(&repo, &branch).await });
                }
            }
            while let Some(result) = searches.join_next().await {
                match result.map_err(|e| internal(e.into()))? {
                    Ok(prs) => found.extend(
                        prs.into_iter()
                            .filter(|pr| is_from_chat(pr, &owners, session.created_at)),
                    ),
                    Err(e) => problem = problem.or(Some(e)),
                }
            }
        }
        // Several opened since the last look: the oldest first.
        found.sort_by_key(|pr| pr.created_at);

        let mut reads = JoinSet::new();
        for row in self.attached(&session.id).await? {
            let last = parse_summary(&row.summary);
            let id = last.as_ref().map_or("", |pr| pr.id.as_str());
            if found
                .iter()
                .any(|pr| pr.url == row.url || (!id.is_empty() && pr.id == id))
            {
                continue;
            }
            // A merged one says nothing new.
            let merged = last.is_some_and(|pr| pr.state == State::Merged);
            let Some((forge, repo, number)) = self.at(&row.url).filter(|_| !merged) else {
                continue;
            };
            reads.spawn(async move { (row.url, forge.pull_request(&repo, number).await) });
        }
        let mut read: Vec<(String, String)> = Vec::new();
        while let Some(result) = reads.join_next().await {
            let (url, result) = result.map_err(|e| internal(e.into()))?;
            match result {
                Ok(pr) => read.push((url, to_row(&pr, source::MANUAL)?.summary)),
                Err(e) => problem = problem.or(Some(e)),
            }
        }

        let found = found
            .iter()
            .map(|pr| Ok((pr.id.clone(), to_row(pr, source::BRANCH)?)))
            .collect::<Result<Vec<_>, ApiError>>()?;
        if !found.is_empty() || !read.is_empty() {
            let id = session.id.clone();
            self.store
                .write(move |c| {
                    for (pr_id, mut row) in found {
                        keep_link(c, &id, &pr_id, &mut row)?;
                        store::attach_found(c, &id, &row)?;
                    }
                    for (url, summary) in &read {
                        store::observe(c, &id, url, summary, Utc::now())?;
                    }
                    Ok(((), Vec::new()))
                })
                .await
                .map_err(internal)?;
        }
        Ok(problem)
    }

    /// The pull request a link points at, and its host.
    fn at(&self, url: &str) -> Option<(Arc<dyn Forge>, Repo, u64)> {
        let url = Url::parse(url).ok()?;
        self.forges.iter().find_map(|f| {
            f.pull_request_at(&url)
                .map(|(repo, number)| (f.clone(), repo, number))
        })
    }

    pub async fn attach(&self, id: &str, input: AttachInput) -> Result<Value, ApiError> {
        let session = self.session(id).await?;
        let hosts = || {
            let names: Vec<_> = self.forges.iter().map(|f| f.name()).collect();
            names.join(" or ")
        };
        let named = parse_named(&input.pr).ok_or_else(|| {
            ApiError::bad_request(
                "INVALID_PR_REFERENCE",
                "Enter a pull request's link, or its number like #12.",
            )
        })?;
        let (candidates, number) = match named {
            Named::Link(url) => self
                .at(url.as_str())
                .map(|(forge, repo, number)| (vec![(forge, repo)], number))
                .ok_or_else(|| {
                    ApiError::bad_request(
                        "PR_URL_UNSUPPORTED",
                        format!("That is not a link to a {} pull request.", hosts()),
                    )
                })?,
            Named::Number(path, number) => {
                let repos = match self.folder(&session).await? {
                    Some((dir, _)) => self.repos(&dir).await,
                    None => Vec::new(),
                };
                let first = repos.first().cloned().ok_or_else(|| {
                    ApiError::conflict(
                        "NO_FORGE_REMOTE",
                        format!(
                            "This chat's repository has no {} remote. Paste the pull request's link instead.",
                            hosts()
                        ),
                    )
                })?;
                match path {
                    None => (repos, number),
                    Some(path) => {
                        let (forge, own) = first;
                        let repo = forge.repo(&own.host, path).ok_or_else(|| {
                            ApiError::bad_request(
                                "INVALID_PR_REFERENCE",
                                format!("{path} is not a repository name."),
                            )
                        })?;
                        (vec![(forge, repo)], number)
                    }
                }
            }
        };
        let pr = first_with(&candidates, number)
            .await
            .map_err(forge_failed)?;
        let mut row = to_row(&pr, source::MANUAL)?;
        let session_id = session.id.clone();
        self.store
            .write(move |c| {
                keep_link(c, &session_id, &pr.id, &mut row)?;
                Ok((store::attach(c, &session_id, &row)?, Vec::new()))
            })
            .await
            .map_err(internal)?;
        self.view(id, None).await
    }

    /// Detaches the attached pull request with this link or number.
    pub async fn detach_named(&self, id: &str, named: &str) -> Result<Value, ApiError> {
        let not_attached = || {
            ApiError::not_found(
                "PR_NOT_ATTACHED",
                "That pull request is not attached to this chat.",
            )
        };
        let wanted = parse_named(named).ok_or_else(not_attached)?;
        let link = match &wanted {
            Named::Link(url) => Some(self.at(url.as_str()).ok_or_else(not_attached)?),
            Named::Number(..) => None,
        };
        let mut matching = Vec::new();
        for row in self.attached(id).await? {
            // Its link when attached, and now: a repository can be renamed.
            let now = parse_summary(&row.summary).map(|pr| pr.url);
            let mut links = [Some(row.url.clone()), now]
                .into_iter()
                .flatten()
                .filter_map(|url| self.at(&url));
            let matches = links.any(|(_, repo, number)| {
                let same = |path: &str, n: u64| repo.path.eq_ignore_ascii_case(path) && number == n;
                match (&wanted, &link) {
                    (_, Some((_, r, n))) => r.host == repo.host && same(&r.path, *n),
                    (Named::Number(Some(path), n), _) => same(path, *n),
                    (Named::Number(None, n), _) => number == *n,
                    (Named::Link(_), None) => false,
                }
            });
            if matches {
                matching.push(row.url);
            }
        }
        match matching.as_slice() {
            [] => Err(not_attached()),
            [url] => self.detach(id, url).await,
            _ => Err(ApiError::conflict(
                "PR_AMBIGUOUS",
                "Several attached pull requests have that number. Use the link instead.",
            )),
        }
    }

    pub async fn detach(&self, id: &str, url: &str) -> Result<Value, ApiError> {
        self.session(id).await?;
        let (session_id, url) = (id.to_string(), url.to_string());
        let (detached, _) = self
            .store
            .write(move |c| {
                let detached = store::detach(c, &session_id, &url, Utc::now())?;
                Ok((detached, Vec::new()))
            })
            .await
            .map_err(internal)?;
        if !detached {
            return Err(ApiError::not_found(
                "PR_NOT_ATTACHED",
                "That pull request is not attached to this chat.",
            ));
        }
        self.view(id, None).await
    }
}

/// The pull request with this number in the first repository that has one:
/// in a fork's checkout it can be in `origin` or in `upstream`.
async fn first_with(repos: &[Hosted], number: u64) -> Result<PullRequest, ForgeError> {
    let mut missing = None;
    for (forge, repo) in repos {
        match forge.pull_request(repo, number).await {
            Err(e @ ForgeError::NotFound(_)) => missing = missing.or(Some(e)),
            done => return done,
        }
    }
    Err(missing.unwrap_or_else(|| ForgeError::NotFound("No such pull request.".into())))
}

impl PullRequests {
    /// The branches whose pull requests are the chat's: its own, and the one
    /// checked out now (agents rename and switch). Never the branch the chat
    /// started from, nor a remote's default branch: pull requests from those
    /// are others'. With them, why a default branch could not be read; the
    /// branch checked out is then left out, since it might be that one.
    async fn branches(
        &self,
        session: &SessionRecord,
        dir: &Path,
        own: bool,
        repos: &[Hosted],
    ) -> (Vec<String>, Option<ForgeError>) {
        let base = branch_name(&session.base_ref);
        let mut out: Vec<String> = Vec::new();
        if !session.branch.is_empty() && session.branch != base {
            out.push(session.branch.clone());
        }
        let current = if own {
            git::output(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await
        } else {
            None
        };
        let Some(current) = current.filter(|b| *b != base && !out.contains(b)) else {
            return (out, None);
        };
        for (forge, repo) in repos {
            match self.default_branch(forge, repo).await {
                Ok(default) if default == current => return (out, None),
                // One this login cannot see has no pull requests to show either.
                Ok(_) | Err(ForgeError::NotFound(_)) => {}
                Err(e) => return (out, Some(e)),
            }
        }
        out.push(current);
        (out, None)
    }

    async fn default_branch(
        &self,
        forge: &Arc<dyn Forge>,
        repo: &Repo,
    ) -> Result<String, ForgeError> {
        let key = (repo.host.clone(), repo.path.clone());
        let known = self
            .defaults
            .lock()
            .expect("defaults lock")
            .get(&key)
            .cloned();
        if let Some(known) = known {
            return Ok(known);
        }
        let branch = forge.default_branch(repo).await?;
        self.defaults
            .lock()
            .expect("defaults lock")
            .insert(key, branch.clone());
        Ok(branch)
    }
}

/// `main` for `refs/heads/main` and `refs/remotes/origin/main`.
fn branch_name(reference: &str) -> &str {
    if let Some(branch) = reference.strip_prefix("refs/heads/") {
        return branch;
    }
    reference
        .strip_prefix("refs/remotes/")
        .and_then(|rest| rest.split_once('/'))
        .map_or("", |(_, branch)| branch)
}

pub async fn list_handler(
    AppState(prs): AppState<Arc<PullRequests>>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(prs.list(&id, q.refresh).await?))
}

pub async fn attach_handler(
    AppState(prs): AppState<Arc<PullRequests>>,
    UrlPath(id): UrlPath<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let input = serde_json::from_slice(&body).map_err(|e| ApiError::invalid_json(&e))?;
    Ok(Json(prs.attach(&id, input).await?))
}

pub async fn detach_handler(
    AppState(prs): AppState<Arc<PullRequests>>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<DetachQuery>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(prs.detach(&id, &q.url).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::{Ci, Decision, MergeState, Mergeability, Reading, Review};
    use std::sync::Mutex;

    /// A host at `forge.test` with `/<owner>/<name>/pr/<n>` links, to show
    /// that nothing here knows about GitHub.
    #[derive(Default)]
    struct FakeForge {
        prs: Mutex<Vec<PullRequest>>,
        down: Mutex<bool>,
        reads: Mutex<Vec<u64>>,
    }

    impl FakeForge {
        fn answer<T>(&self, value: Result<T, ForgeError>) -> Result<T, ForgeError> {
            if *self.down.lock().unwrap() {
                return Err(ForgeError::Failed("down".into()));
            }
            value
        }
    }

    impl Forge for FakeForge {
        fn name(&self) -> &'static str {
            "Fake"
        }
        fn repo(&self, host: &str, path: &str) -> Option<Repo> {
            (host == "forge.test").then(|| Repo {
                host: host.into(),
                path: path.into(),
            })
        }
        fn pull_request_at(&self, url: &Url) -> Option<(Repo, u64)> {
            let (path, number) = url.path().trim_start_matches('/').split_once("/pr/")?;
            Some((self.repo(url.host_str()?, path)?, number.parse().ok()?))
        }
        fn pull_request<'a>(&'a self, repo: &'a Repo, number: u64) -> Reading<'a, PullRequest> {
            Box::pin(async move {
                self.reads.lock().unwrap().push(number);
                let prs = self.prs.lock().unwrap().clone();
                self.answer(
                    prs.into_iter()
                        .find(|pr| pr.repo == repo.path && pr.number == number)
                        .ok_or_else(|| ForgeError::NotFound("none".into())),
                )
            })
        }
        fn default_branch<'a>(&'a self, repo: &'a Repo) -> Reading<'a, String> {
            Box::pin(async move {
                let upstream = repo.path == "upstream/app";
                self.answer(Ok(if upstream { "develop" } else { "main" }.into()))
            })
        }
        fn pull_requests_from<'a>(
            &'a self,
            repo: &'a Repo,
            branch: &'a str,
        ) -> Reading<'a, Vec<PullRequest>> {
            Box::pin(async move {
                let mut prs = self.prs.lock().unwrap().clone();
                prs.retain(|pr| pr.repo == repo.path && pr.source_branch == branch);
                self.answer(Ok(prs))
            })
        }
    }

    fn pr(number: u64, branch: &str) -> PullRequest {
        PullRequest {
            id: format!("id-{number}"),
            url: format!("https://forge.test/acme/app/pr/{number}"),
            provider: "fake".into(),
            host: "forge.test".into(),
            repo: "acme/app".into(),
            number,
            title: format!("PR {number}"),
            state: State::Open,
            author: "ada".into(),
            source_branch: branch.into(),
            source_owner: "acme".into(),
            target_branch: "main".into(),
            head_sha: "abc".into(),
            additions: 1,
            deletions: 0,
            changed_files: 1,
            ci: Ci::from_checks(Vec::new()),
            review: Review {
                decision: Decision::None,
            },
            mergeability: Mergeability {
                state: MergeState::Unknown,
            },
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    struct Setup {
        prs: PullRequests,
        forge: Arc<FakeForge>,
        dir: tempfile::TempDir,
    }

    /// Chat `app-1` on branch `orchestrator/app-1`, in a repository whose
    /// `origin` is `acme/app`.
    async fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        for args in [
            &["init", "-q", "-b", "orchestrator/app-1"][..],
            &["remote", "add", "backup", "/srv/app.git"],
            &["remote", "add", "origin", "git@forge.test:acme/app.git"],
        ] {
            git::output(dir.path(), args).await.unwrap();
        }
        let db = Store::open_in_memory().unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        db.write(move |c| {
            c.execute(
                "INSERT INTO sessions (id, project_id, number, harness, workspace_path, branch,
                     base_ref, activity_state, created_at, updated_at, last_activity_at)
                 VALUES ('app-1', 'app', 1, 'claude-code', ?1, 'orchestrator/app-1',
                     'refs/remotes/origin/main', 'idle', ?2, ?2, ?2)",
                [path, "2026-01-01T00:00:00.000000Z".to_string()],
            )?;
            Ok(((), Vec::new()))
        })
        .await
        .unwrap();
        let forge = Arc::new(FakeForge::default());
        Setup {
            prs: PullRequests::with_forges(db, vec![forge.clone()]),
            forge,
            dir,
        }
    }

    fn numbers(view: &Value) -> Vec<u64> {
        let prs = view["prs"].as_array().unwrap();
        prs.iter().map(|p| p["number"].as_u64().unwrap()).collect()
    }

    async fn attach(s: &Setup, pr: &str) -> Result<Value, ApiError> {
        s.prs.attach("app-1", AttachInput { pr: pr.into() }).await
    }

    #[tokio::test]
    async fn pull_requests_from_the_chats_branches_attach_themselves() {
        let s = setup().await;
        *s.forge.prs.lock().unwrap() = vec![
            pr(1, "orchestrator/app-1"),
            pr(2, "someone-else"),
            PullRequest {
                source_owner: "stranger".into(),
                ..pr(3, "orchestrator/app-1")
            },
            PullRequest {
                state: State::Merged,
                created_at: "2025-01-01T00:00:00Z".parse().unwrap(),
                ..pr(4, "orchestrator/app-1")
            },
            pr(5, "feat/renamed"),
            pr(6, "main"),
        ];
        // Reading what is stored asks nobody.
        assert_eq!(numbers(&s.prs.list("app-1", false).await.unwrap()), [0; 0]);
        let view = s.prs.list("app-1", true).await.unwrap();
        assert_eq!(numbers(&view), [1]);
        assert_eq!(view["prs"][0]["source"], "branch");
        assert!(view.get("problem").is_none());

        // The agent switches to a branch of another name, then to main.
        for (branch, expected) in [("feat/renamed", &[1, 5]), ("main", &[1, 5])] {
            let head = format!("refs/heads/{branch}");
            git::output(s.dir.path(), &["symbolic-ref", "HEAD", &head])
                .await
                .unwrap();
            let view = s.prs.list("app-1", true).await.unwrap();
            assert_eq!(numbers(&view), expected, "{branch}");
        }
    }

    #[tokio::test]
    async fn several_attach_by_link_and_number() {
        let s = setup().await;
        *s.forge.prs.lock().unwrap() = vec![
            pr(7, "x"),
            pr(8, "y"),
            PullRequest {
                repo: "acme/lib".into(),
                url: "https://forge.test/acme/lib/pr/9".into(),
                ..pr(9, "z")
            },
        ];
        attach(&s, " https://forge.test/acme/app/pr/7 ")
            .await
            .unwrap();
        attach(&s, "#8").await.unwrap();
        attach(&s, "8").await.unwrap();
        let view = attach(&s, "acme/lib#9").await.unwrap();
        assert_eq!(numbers(&view), [7, 8, 9]);
        assert_eq!(view["prs"][0]["source"], "manual");

        for (input, code) in [
            ("", "INVALID_PR_REFERENCE"),
            ("nope", "INVALID_PR_REFERENCE"),
            ("#0", "INVALID_PR_REFERENCE"),
            ("https://other.test/a/b/pr/1", "PR_URL_UNSUPPORTED"),
            ("#404", "PR_NOT_FOUND"),
        ] {
            assert_eq!(attach(&s, input).await.unwrap_err().code, code, "{input}");
        }
        git::output(s.dir.path(), &["remote", "remove", "origin"])
            .await
            .unwrap();
        assert_eq!(attach(&s, "#7").await.unwrap_err().code, "NO_FORGE_REMOTE");
    }

    #[tokio::test]
    async fn a_fork_finds_numbers_upstream_and_skips_its_default_branch() {
        let s = setup().await;
        let upstream = "git@forge.test:upstream/app.git";
        git::output(s.dir.path(), &["remote", "add", "upstream", upstream])
            .await
            .unwrap();
        let theirs = |number, branch: &str| PullRequest {
            repo: "upstream/app".into(),
            url: format!("https://forge.test/upstream/app/pr/{number}"),
            source_owner: "upstream".into(),
            ..pr(number, branch)
        };
        *s.forge.prs.lock().unwrap() = vec![pr(12, "x"), theirs(13, "y"), theirs(14, "develop")];
        attach(&s, "#12").await.unwrap();
        let view = attach(&s, "#13").await.unwrap();
        assert_eq!(numbers(&view), [12, 13]);
        assert_eq!(view["prs"][1]["repo"], "upstream/app");
        assert_eq!(attach(&s, "#99").await.unwrap_err().code, "PR_NOT_FOUND");

        // The agent looks at upstream's default branch.
        git::output(
            s.dir.path(),
            &["symbolic-ref", "HEAD", "refs/heads/develop"],
        )
        .await
        .unwrap();
        let view = s.prs.list("app-1", true).await.unwrap();
        assert_eq!(numbers(&view), [12, 13]);
    }

    #[tokio::test]
    async fn a_renamed_repository_keeps_its_pull_requests() {
        let s = setup().await;
        *s.forge.prs.lock().unwrap() = vec![pr(1, "orchestrator/app-1")];
        s.prs.list("app-1", true).await.unwrap();
        // The host still answers for the old name, with the new link.
        let renamed = "https://forge.test/acme/core/pr/1";
        s.forge.prs.lock().unwrap()[0].url = renamed.into();
        let view = s.prs.list("app-1", true).await.unwrap();
        assert_eq!(numbers(&view), [1]);
        // Its new link names it too, and detaching it still holds.
        s.prs.detach_named("app-1", renamed).await.unwrap();
        assert_eq!(numbers(&s.prs.list("app-1", true).await.unwrap()), [0; 0]);
    }

    #[test]
    fn a_pull_request_has_every_field_the_go_schema_requires() {
        let mut value = serde_json::to_value(pr(1, "x")).unwrap();
        value["ci"]["checks"] = json!([
            { "name": "a", "status": "failed" }, { "name": "b", "status": "passed" }
        ]);
        fill_in(&mut value);
        for path in [
            "/headSha",
            "/labels",
            "/requestedReviewers",
            "/commits",
            "/commitCount",
            "/ci/autoInjectCI",
            "/review/unresolvedBy",
            "/review/hasUnresolvedHumanComments",
            "/mergeability/reasons",
            "/mergeability/prUrl",
        ] {
            assert!(value.pointer(path).is_some(), "{path}");
        }
        assert_eq!(
            value["ci"]["failingChecks"],
            json!([{ "name": "a", "status": "failed", "conclusion": "failed" }])
        );
    }

    #[tokio::test]
    async fn a_detached_one_stays_detached_until_attached_by_hand() {
        let s = setup().await;
        *s.forge.prs.lock().unwrap() = vec![pr(1, "orchestrator/app-1")];
        let url = "https://forge.test/acme/app/pr/1";
        s.prs.list("app-1", true).await.unwrap();
        assert_eq!(numbers(&s.prs.detach("app-1", url).await.unwrap()), [0; 0]);
        assert_eq!(numbers(&s.prs.list("app-1", true).await.unwrap()), [0; 0]);
        let again = s.prs.detach("app-1", url).await.unwrap_err();
        assert_eq!(again.code, "PR_NOT_ATTACHED");
        for named in ["#1", "acme/app#1", url] {
            assert_eq!(numbers(&attach(&s, "#1").await.unwrap()), [1]);
            let left = s.prs.detach_named("app-1", named).await.unwrap();
            assert_eq!(numbers(&left), [0; 0], "{named}");
        }
        let other = s.prs.detach_named("app-1", "#2").await.unwrap_err();
        assert_eq!(other.code, "PR_NOT_ATTACHED");
        assert_eq!(numbers(&attach(&s, "#1").await.unwrap()), [1]);
        assert_eq!(numbers(&s.prs.list("app-1", true).await.unwrap()), [1]);
    }

    #[tokio::test]
    async fn a_refresh_follows_the_host_and_survives_it_being_down() {
        let s = setup().await;
        *s.forge.prs.lock().unwrap() = vec![pr(7, "x")];
        attach(&s, "#7").await.unwrap();

        *s.forge.down.lock().unwrap() = true;
        let view = s.prs.list("app-1", true).await.unwrap();
        assert_eq!(numbers(&view), [7], "what was known stays");
        assert_eq!(view["problem"]["code"], "FORGE_FAILED");

        *s.forge.down.lock().unwrap() = false;
        s.forge.prs.lock().unwrap()[0].state = State::Merged;
        let view = s.prs.list("app-1", true).await.unwrap();
        assert_eq!(view["prs"][0]["state"], "merged");
        // A merged one is not asked about again.
        s.forge.reads.lock().unwrap().clear();
        s.prs.list("app-1", true).await.unwrap();
        assert_eq!(*s.forge.reads.lock().unwrap(), [0; 0]);
    }

    #[test]
    fn base_refs_name_their_branch() {
        assert_eq!(branch_name("refs/heads/feat/x"), "feat/x");
        assert_eq!(branch_name("refs/remotes/origin/main"), "main");
        assert_eq!(branch_name("HEAD"), "");
    }
}
