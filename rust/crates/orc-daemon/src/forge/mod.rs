//! Code hosts ("forges") and their pull requests.
//!
//! [`Forge`] is all the rest of the daemon knows about a host: which remotes
//! and links are its own, and how to read pull requests from it. GitHub is the
//! only one so far ([`github`]). To add GitLab or Forgejo, implement the trait
//! and list it in [`all`]; storage, the API and the desktop work from
//! [`PullRequest`] and need no change.

pub mod github;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use url::Url;

/// Every code host orc can read pull requests from.
pub fn all() -> Vec<Arc<dyn Forge>> {
    vec![Arc::new(github::GitHub::new())]
}

/// A repository on a code host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    pub host: String,
    /// `owner/name`; a host with nested groups has more parts.
    pub path: String,
}

impl Repo {
    /// Everything before the name: the user, organization or group.
    pub fn owner(&self) -> &str {
        self.path.rsplit_once('/').map_or("", |(owner, _)| owner)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Draft,
    Open,
    Merged,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Unknown,
    Queued,
    InProgress,
    Passed,
    Failed,
    Skipped,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub status: CheckStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// What the checks add up to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiState {
    /// There are none, or none said anything.
    Unknown,
    Pending,
    Passing,
    Failing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ci {
    pub state: CiState,
    pub checks: Vec<Check>,
}

impl Ci {
    /// One failed check fails the lot, also while others still run.
    pub fn from_checks(checks: Vec<Check>) -> Self {
        use CheckStatus::*;
        let any = |wanted: &[CheckStatus]| checks.iter().any(|c| wanted.contains(&c.status));
        let state = if any(&[Failed, Cancelled]) {
            CiState::Failing
        } else if any(&[Queued, InProgress]) {
            CiState::Pending
        } else if any(&[Passed]) {
            CiState::Passing
        } else {
            CiState::Unknown
        };
        Self { state, checks }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    None,
    Approved,
    ChangesRequested,
    ReviewRequired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub decision: Decision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeState {
    Unknown,
    Mergeable,
    Conflicting,
    Blocked,
    Unstable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mergeability {
    pub state: MergeState,
}

/// A pull request (GitLab: merge request) as its host describes it. Field
/// names and values follow the Go daemon's `SessionPRSummary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
    /// The host's own id for it, which stays when its repository is renamed.
    #[serde(default)]
    pub id: String,
    pub url: String,
    /// `github`, `gitlab` or `forgejo` (the Go daemon's names).
    pub provider: String,
    pub host: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub state: State,
    pub author: String,
    pub source_branch: String,
    /// Who owns the repository the branch is in; empty when it is gone.
    pub source_owner: String,
    pub target_branch: String,
    pub head_sha: String,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    pub ci: Ci,
    pub review: Review,
    pub mergeability: Mergeability,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Why a host could not be read. The messages are shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgeError {
    /// The tool orc reads the host with is missing.
    NotInstalled(String),
    NotSignedIn(String),
    /// No such pull request or repository, or this login cannot see it.
    NotFound(String),
    Failed(String),
}

impl ForgeError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotInstalled(_) => "FORGE_CLI_MISSING",
            Self::NotSignedIn(_) => "FORGE_NOT_SIGNED_IN",
            Self::NotFound(_) => "PR_NOT_FOUND",
            Self::Failed(_) => "FORGE_FAILED",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Self::NotInstalled(m) | Self::NotSignedIn(m) | Self::NotFound(m) | Self::Failed(m) => m,
        }
    }
}

pub type Reading<'a, T> = Pin<Box<dyn Future<Output = Result<T, ForgeError>> + Send + 'a>>;

pub trait Forge: Send + Sync {
    /// The host's name as shown to the user.
    fn name(&self) -> &'static str;

    /// The repository behind a git remote, if this host serves it.
    fn repo(&self, host: &str, path: &str) -> Option<Repo>;

    /// The pull request a link points at (also at one of its tabs), if it is
    /// on this host.
    fn pull_request_at(&self, url: &Url) -> Option<(Repo, u64)>;

    fn pull_request<'a>(&'a self, repo: &'a Repo, number: u64) -> Reading<'a, PullRequest>;

    /// The branch the repository's pull requests go to unless told otherwise.
    fn default_branch<'a>(&'a self, repo: &'a Repo) -> Reading<'a, String>;

    /// The pull requests to `repo` from a branch with this name, in any state
    /// and from any fork.
    fn pull_requests_from<'a>(
        &'a self,
        repo: &'a Repo,
        branch: &'a str,
    ) -> Reading<'a, Vec<PullRequest>>;
}

/// The host and path of a git remote: `https://host/path.git`,
/// `ssh://git@host:22/path` or `git@host:path.git`. `None` for a local one.
pub fn parse_remote(remote: &str) -> Option<(String, String)> {
    let remote = remote.trim();
    let (host, path) = if remote.contains("://") {
        let url = Url::parse(remote).ok()?;
        if !matches!(url.scheme(), "https" | "http" | "ssh" | "git") {
            return None;
        }
        (url.host_str()?.to_string(), url.path().to_string())
    } else {
        let (host, path) = remote.split_once(':')?;
        let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
        // A one-letter host is a Windows drive.
        if host.len() < 2 || host.contains(['/', '\\']) {
            return None;
        }
        (host.to_string(), path.to_string())
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (!path.is_empty()).then(|| (host.to_ascii_lowercase(), path.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_of_every_shape_parse() {
        for remote in [
            "https://github.com/acme/app.git",
            "https://user:token@GitHub.com/acme/app",
            "ssh://git@github.com:22/acme/app.git",
            "git@github.com:acme/app.git",
            "github.com:acme/app/",
        ] {
            assert_eq!(
                parse_remote(remote),
                Some(("github.com".into(), "acme/app".into())),
                "{remote}"
            );
        }
        assert_eq!(
            parse_remote("git@gitlab.example:group/sub/app.git"),
            Some(("gitlab.example".into(), "group/sub/app".into()))
        );
        for local in [
            "/srv/git/app.git",
            "C:\\repos\\app",
            "C:/repos/app",
            "file:///srv/app.git",
            "../app",
            "",
        ] {
            assert_eq!(parse_remote(local), None, "{local}");
        }
    }

    #[test]
    fn checks_add_up() {
        use CheckStatus::*;
        let state = |statuses: &[CheckStatus]| {
            Ci::from_checks(
                statuses
                    .iter()
                    .map(|&status| Check {
                        name: "c".into(),
                        status,
                        url: None,
                    })
                    .collect(),
            )
            .state
        };
        assert_eq!(state(&[]), CiState::Unknown);
        assert_eq!(state(&[Skipped]), CiState::Unknown);
        assert_eq!(state(&[Passed, Skipped]), CiState::Passing);
        assert_eq!(state(&[Passed, InProgress]), CiState::Pending);
        assert_eq!(state(&[Failed, InProgress]), CiState::Failing);
    }
}
