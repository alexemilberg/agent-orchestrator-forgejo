//! Per-session git worktrees, as the Go daemon's `gitworktree` adapter:
//!
//! - A session works in `<data>/worktrees/<project id>/<session id>` on a new
//!   branch `orchestrator/<session id>` (`-2`, `-3`, ... if that name is
//!   taken), started from the repository's default branch.
//! - The default branch is the one the remote advertises: the cached
//!   `origin/HEAD`, else asking `origin` for its HEAD; it is fetched first, so
//!   the session starts from the latest commit. A repository without a remote
//!   has no such default; where the Go daemon then asks the user to configure
//!   one, this port starts from the project's current branch (or commit).
//! - Removing a worktree never throws work away: one with uncommitted changes
//!   is kept, and the branch is deleted only if it never moved from where it
//!   started (commits on it belong to the user).
//!
//! Git operations on one repository are serialised: worktree metadata is
//! shared by all of a repository's worktrees.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::git;

/// The first segment of every session branch (Go: `domain.SessionBranchPrefix`).
pub const BRANCH_PREFIX: &str = "orchestrator";

/// Local git work (checking out a large repository can take a while).
const LOCAL_TIMEOUT: Duration = Duration::from_secs(120);
/// Deleting a worktree, build output and all, in the background. Many
/// gigabytes of small files can take minutes on Windows.
const REMOVE_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Asking the remote for its default and fetching it.
const NETWORK_TIMEOUT: Duration = Duration::from_secs(15);

/// Where a new session branch starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    /// `refs/remotes/origin/<branch>`, `refs/heads/<branch>` or `HEAD` (detached).
    pub reference: String,
    pub sha: String,
}

/// A session's worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
    pub base_ref: String,
    pub base_sha: String,
}

/// What removing a worktree did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    /// The folder is gone; `branch_deleted` when the branch had no new commits.
    Removed { branch_deleted: bool },
    /// Kept: it has uncommitted changes (modified or untracked files).
    KeptDirty,
}

pub struct Worktrees {
    root: PathBuf,
    locks: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
}

fn args<const N: usize>(items: [&dyn AsRef<std::ffi::OsStr>; N]) -> Vec<OsString> {
    items
        .iter()
        .map(|item| item.as_ref().to_os_string())
        .collect()
}

impl Worktrees {
    /// Worktrees live under `root` (the daemon's `<data>/worktrees`).
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn path_for(&self, project_id: &str, session_id: &str) -> PathBuf {
        self.root.join(project_id).join(session_id)
    }

    /// The directory worktrees are created under.
    pub fn managed_root(&self) -> &Path {
        &self.root
    }

    /// Whether `path` is one of this daemon's worktree folders.
    pub fn manages(&self, path: &Path) -> bool {
        path.starts_with(&self.root)
    }

    fn lock_for(&self, repo: &Path) -> Arc<tokio::sync::Mutex<()>> {
        let key = std::fs::canonicalize(repo).unwrap_or_else(|_| repo.to_path_buf());
        self.locks
            .lock()
            .expect("worktree locks")
            .entry(key)
            .or_default()
            .clone()
    }

    /// A new worktree and branch for a session.
    pub async fn create(
        &self,
        repo: &Path,
        project_id: &str,
        session_id: &str,
    ) -> Result<Worktree, String> {
        let lock = self.lock_for(repo);
        let _guard = lock.lock().await;

        let base = resolve_base(repo).await?;
        let wanted = format!("{BRANCH_PREFIX}/{session_id}");
        git::run(
            repo,
            &["check-ref-format", "--branch", &wanted],
            LOCAL_TIMEOUT,
        )
        .await
        .map_err(|e| format!("{wanted} is not a valid branch name: {e}"))?;
        let mut branch = wanted.clone();
        let mut n = 2;
        while branch_exists(repo, &branch).await {
            if n > 100 {
                return Err(format!("No unused branch name for {wanted}"));
            }
            branch = format!("{wanted}-{n}");
            n += 1;
        }

        let path = self.path_for(project_id, session_id);
        if std::fs::read_dir(&path).is_ok_and(|mut entries| entries.next().is_some()) {
            return Err(format!(
                "The worktree folder {} already exists",
                path.display()
            ));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
        }
        git::run(
            repo,
            &args([&"worktree", &"add", &"-b", &branch, &path, &base.sha]),
            LOCAL_TIMEOUT,
        )
        .await
        .map_err(|e| format!("Could not create the worktree: {e}"))?;

        Ok(Worktree {
            path,
            branch,
            base_ref: base.reference,
            base_sha: base.sha,
        })
    }

    /// Makes sure the session's worktree exists: if its folder was deleted,
    /// it is checked out again from the session's branch.
    pub async fn ensure(&self, repo: &Path, path: &Path, branch: &str) -> Result<(), String> {
        if path.join(".git").exists() {
            return Ok(());
        }
        let lock = self.lock_for(repo);
        let _guard = lock.lock().await;
        if !branch_exists(repo, branch).await {
            return Err(format!(
                "The worktree folder is gone and its branch {branch} no longer exists."
            ));
        }
        // Forget the deleted folder's registration before adding it again.
        let _ = git::run(repo, &["worktree", "prune"], LOCAL_TIMEOUT).await;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
        }
        git::run(
            repo,
            &args([&"worktree", &"add", &path, &branch]),
            LOCAL_TIMEOUT,
        )
        .await
        .map(|_| ())
        .map_err(|e| format!("Could not check out {branch} again: {e}"))
    }

    /// Removes a session's worktree unless it has uncommitted changes, then
    /// deletes its branch if the branch never moved from `base_sha`.
    pub async fn remove(
        &self,
        repo: &Path,
        path: &Path,
        branch: &str,
        base_sha: &str,
    ) -> Result<Removal, String> {
        if !self.manages(path) {
            return Err(format!(
                "{} is not a worktree this daemon manages",
                path.display()
            ));
        }
        let lock = self.lock_for(repo);
        let _guard = lock.lock().await;

        if path.exists()
            && let Err(err) =
                git::run(repo, &args([&"worktree", &"remove", &path]), REMOVE_TIMEOUT).await
        {
            let status = git::run(path, &["status", "--porcelain"], LOCAL_TIMEOUT).await;
            match status {
                Ok(changes) if !changes.is_empty() => return Ok(Removal::KeptDirty),
                // Clean, yet refused: git never removes a worktree with an
                // initialised submodule without --force. Status counts a
                // submodule's own changes, so nothing uncommitted is lost.
                Ok(_) => {
                    git::run(
                        repo,
                        &args([&"worktree", &"remove", &"--force", &path]),
                        REMOVE_TIMEOUT,
                    )
                    .await
                    .map_err(|e| format!("Could not remove the worktree: {e}"))?;
                }
                Err(_) => return Err(format!("Could not remove the worktree: {err}")),
            }
        }
        let _ = git::run(repo, &["worktree", "prune"], LOCAL_TIMEOUT).await;
        if path.exists() {
            // Ignored files git left behind, or an unregistered folder.
            let _ = std::fs::remove_dir_all(path);
        }

        let mut branch_deleted = false;
        if !branch.is_empty() && !base_sha.is_empty() {
            let reference = format!("refs/heads/{branch}");
            // Compare-and-delete: only if the branch still points at its base.
            branch_deleted = git::run(
                repo,
                &["update-ref", "-d", &reference, base_sha],
                LOCAL_TIMEOUT,
            )
            .await
            .is_ok();
        }
        Ok(Removal::Removed { branch_deleted })
    }
}

async fn branch_exists(repo: &Path, branch: &str) -> bool {
    git::run(
        repo,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
        LOCAL_TIMEOUT,
    )
    .await
    .is_ok()
}

/// The commit a new session branch starts from (see the module docs).
pub async fn resolve_base(repo: &Path) -> Result<Base, String> {
    let mut remote_branch = git::run(
        repo,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
        LOCAL_TIMEOUT,
    )
    .await
    .ok()
    .and_then(|r| r.strip_prefix("refs/remotes/origin/").map(str::to_string));
    if remote_branch.is_none()
        && git::run(repo, &["remote", "get-url", "origin"], LOCAL_TIMEOUT)
            .await
            .is_ok()
    {
        // `ref: refs/heads/main\tHEAD` is the line naming the default branch.
        remote_branch = git::run(
            repo,
            &["ls-remote", "--symref", "origin", "HEAD"],
            NETWORK_TIMEOUT,
        )
        .await
        .ok()
        .and_then(|out| {
            out.lines().find_map(|line| {
                line.strip_prefix("ref: refs/heads/")
                    .and_then(|rest| rest.split_whitespace().next())
                    .map(str::to_string)
            })
        });
    }
    if let Some(branch) = remote_branch {
        let reference = format!("refs/remotes/origin/{branch}");
        let refspec = format!("+refs/heads/{branch}:{reference}");
        if let Err(err) = git::run(
            repo,
            &["fetch", "--no-tags", "origin", &refspec],
            NETWORK_TIMEOUT,
        )
        .await
        {
            tracing::warn!(repo = %repo.display(), error = %err, "could not fetch the default branch; using the last fetched commit");
        }
        if let Ok(sha) = rev_parse(repo, &reference).await {
            return Ok(Base { reference, sha });
        }
    }
    // No remote default: start from what the project has checked out.
    let reference = match git::run(
        repo,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        LOCAL_TIMEOUT,
    )
    .await
    {
        Ok(branch) => format!("refs/heads/{branch}"),
        Err(_) => "HEAD".to_string(),
    };
    let sha = rev_parse(repo, &reference)
        .await
        .map_err(|e| format!("The repository has no commit to start from: {e}"))?;
    Ok(Base { reference, sha })
}

async fn rev_parse(repo: &Path, reference: &str) -> Result<String, String> {
    git::run(
        repo,
        &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
        LOCAL_TIMEOUT,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=orcd",
                "-c",
                "user.email=orcd@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=trunk",
            ])
            .args(args)
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(dir: &Path, file: &str) -> String {
        std::fs::write(dir.join(file), file).unwrap();
        git(dir, &["add", file]);
        git(dir, &["commit", "-q", "-m", file]);
        git(dir, &["rev-parse", "HEAD"])
    }

    fn repo(parent: &Path, name: &str) -> PathBuf {
        let dir = parent.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        commit(&dir, "README.md");
        dir
    }

    fn setup() -> (tempfile::TempDir, PathBuf, Worktrees) {
        let tmp = tempfile::tempdir().unwrap();
        let repo = repo(tmp.path(), "app");
        let wt = Worktrees::new(tmp.path().join("data").join("worktrees"));
        (tmp, repo, wt)
    }

    #[tokio::test]
    async fn a_repository_without_a_remote_starts_from_its_current_branch() {
        let (_tmp, repo, wt) = setup();
        let head = git(&repo, &["rev-parse", "HEAD"]);
        let w = wt.create(&repo, "app", "app-1").await.unwrap();
        assert_eq!(w.branch, "orchestrator/app-1");
        assert_eq!(w.base_ref, "refs/heads/trunk");
        assert_eq!(w.base_sha, head);
        assert_eq!(w.path, wt.path_for("app", "app-1"));
        assert!(
            w.path.join("README.md").is_file(),
            "the worktree has the files"
        );
        assert_eq!(
            git(&w.path, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "orchestrator/app-1"
        );
        assert_eq!(
            git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "trunk",
            "the project folder is untouched"
        );
    }

    #[tokio::test]
    async fn a_cloned_repository_starts_from_the_fetched_remote_default() {
        let tmp = tempfile::tempdir().unwrap();
        // A remote with `trunk`, a clone of it on another branch, and a newer
        // commit on the remote that the clone has not fetched yet.
        let upstream = repo(tmp.path(), "upstream");
        let bare = tmp.path().join("origin.git");
        git(
            tmp.path(),
            &[
                "clone",
                "-q",
                "--bare",
                upstream.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        let local = tmp.path().join("local");
        git(
            tmp.path(),
            &[
                "clone",
                "-q",
                bare.to_str().unwrap(),
                local.to_str().unwrap(),
            ],
        );
        git(&local, &["checkout", "-q", "-b", "feature"]);
        commit(&local, "feature.txt");
        let pusher = tmp.path().join("pusher");
        git(
            tmp.path(),
            &[
                "clone",
                "-q",
                bare.to_str().unwrap(),
                pusher.to_str().unwrap(),
            ],
        );
        let newest = commit(&pusher, "newer.txt");
        git(&pusher, &["push", "-q", "origin", "trunk"]);

        let wt = Worktrees::new(tmp.path().join("worktrees"));
        let w = wt.create(&local, "local", "local-1").await.unwrap();
        assert_eq!(
            w.base_ref, "refs/remotes/origin/trunk",
            "the remote default, not the checked-out branch"
        );
        assert_eq!(w.base_sha, newest, "fetched before starting");
        assert!(w.path.join("newer.txt").is_file());
        assert!(!w.path.join("feature.txt").exists());
    }

    #[tokio::test]
    async fn the_remote_is_asked_when_no_default_is_cached() {
        let tmp = tempfile::tempdir().unwrap();
        let upstream = repo(tmp.path(), "upstream");
        let local = repo(tmp.path(), "local");
        git(
            &local,
            &["remote", "add", "origin", upstream.to_str().unwrap()],
        );
        let upstream_head = git(&upstream, &["rev-parse", "HEAD"]);
        let base = resolve_base(&local).await.unwrap();
        assert_eq!(base.reference, "refs/remotes/origin/trunk");
        assert_eq!(base.sha, upstream_head);
    }

    #[tokio::test]
    async fn taken_branch_names_get_a_suffix() {
        let (_tmp, repo, wt) = setup();
        git(&repo, &["branch", "orchestrator/app-1"]);
        let w = wt.create(&repo, "app", "app-1").await.unwrap();
        assert_eq!(w.branch, "orchestrator/app-1-2");
    }

    #[tokio::test]
    async fn removing_a_clean_worktree_deletes_it_and_its_unchanged_branch() {
        let (_tmp, repo, wt) = setup();
        let w = wt.create(&repo, "app", "app-1").await.unwrap();
        let removal = wt
            .remove(&repo, &w.path, &w.branch, &w.base_sha)
            .await
            .unwrap();
        assert_eq!(
            removal,
            Removal::Removed {
                branch_deleted: true
            }
        );
        assert!(!w.path.exists());
        assert!(!branch_exists(&repo, &w.branch).await);
        assert!(!git(&repo, &["worktree", "list"]).contains("app-1"));
    }

    #[tokio::test]
    async fn a_branch_with_commits_is_kept() {
        let (_tmp, repo, wt) = setup();
        let w = wt.create(&repo, "app", "app-1").await.unwrap();
        commit(&w.path, "work.txt");
        let removal = wt
            .remove(&repo, &w.path, &w.branch, &w.base_sha)
            .await
            .unwrap();
        assert_eq!(
            removal,
            Removal::Removed {
                branch_deleted: false
            }
        );
        assert!(!w.path.exists());
        assert!(
            branch_exists(&repo, &w.branch).await,
            "commits belong to the user"
        );
    }

    #[tokio::test]
    async fn a_worktree_with_uncommitted_changes_is_kept() {
        let (_tmp, repo, wt) = setup();
        let w = wt.create(&repo, "app", "app-1").await.unwrap();
        std::fs::write(w.path.join("draft.txt"), "unsaved").unwrap();
        let removal = wt
            .remove(&repo, &w.path, &w.branch, &w.base_sha)
            .await
            .unwrap();
        assert_eq!(removal, Removal::KeptDirty);
        assert!(w.path.join("draft.txt").is_file());
        assert!(branch_exists(&repo, &w.branch).await);
    }

    /// A project with a submodule, and a worktree with it initialised.
    async fn worktree_with_submodule() -> (tempfile::TempDir, PathBuf, Worktrees, Worktree) {
        let (tmp, repo, wt) = setup();
        let lib = super::tests::repo(tmp.path(), "lib");
        let file = ["-c", "protocol.file.allow=always"];
        git(
            &repo,
            &[
                file[0],
                file[1],
                "submodule",
                "add",
                "-q",
                lib.to_str().unwrap(),
                "lib",
            ],
        );
        git(&repo, &["commit", "-q", "-m", "lib"]);
        let w = wt.create(&repo, "app", "app-1").await.unwrap();
        git(
            &w.path,
            &[file[0], file[1], "submodule", "update", "-q", "--init"],
        );
        assert!(w.path.join("lib").join("README.md").is_file());
        (tmp, repo, wt, w)
    }

    #[tokio::test]
    async fn a_clean_worktree_with_a_submodule_is_removed() {
        let (_tmp, repo, wt, w) = worktree_with_submodule().await;
        let removal = wt
            .remove(&repo, &w.path, &w.branch, &w.base_sha)
            .await
            .unwrap();
        assert_eq!(
            removal,
            Removal::Removed {
                branch_deleted: true
            }
        );
        assert!(!w.path.exists());
    }

    #[tokio::test]
    async fn a_submodule_with_uncommitted_changes_keeps_the_worktree() {
        let (_tmp, repo, wt, w) = worktree_with_submodule().await;
        std::fs::write(w.path.join("lib").join("README.md"), "edited").unwrap();
        let removal = wt
            .remove(&repo, &w.path, &w.branch, &w.base_sha)
            .await
            .unwrap();
        assert_eq!(removal, Removal::KeptDirty);
        assert!(w.path.join("lib").join("README.md").is_file());
    }

    #[tokio::test]
    async fn a_deleted_folder_is_checked_out_again_or_cleaned_up() {
        let (_tmp, repo, wt) = setup();
        let w = wt.create(&repo, "app", "app-1").await.unwrap();
        std::fs::remove_dir_all(&w.path).unwrap();
        wt.ensure(&repo, &w.path, &w.branch).await.unwrap();
        assert!(w.path.join("README.md").is_file());
        assert_eq!(
            git(&w.path, &["rev-parse", "--abbrev-ref", "HEAD"]),
            w.branch
        );

        std::fs::remove_dir_all(&w.path).unwrap();
        let removal = wt
            .remove(&repo, &w.path, &w.branch, &w.base_sha)
            .await
            .unwrap();
        assert_eq!(
            removal,
            Removal::Removed {
                branch_deleted: true
            }
        );

        let err = wt.ensure(&repo, &w.path, &w.branch).await.unwrap_err();
        assert!(err.contains("no longer exists"), "{err}");
    }

    #[tokio::test]
    async fn only_managed_folders_are_removed() {
        let (_tmp, repo, wt) = setup();
        let err = wt.remove(&repo, &repo, "trunk", "x").await.unwrap_err();
        assert!(err.contains("not a worktree this daemon manages"), "{err}");
        assert!(repo.join("README.md").is_file());
    }

    #[tokio::test]
    async fn two_sessions_get_separate_worktrees_at_the_same_time() {
        let (_tmp, repo, wt) = setup();
        let wt = Arc::new(wt);
        let (a, b) = tokio::join!(
            wt.create(&repo, "app", "app-1"),
            wt.create(&repo, "app", "app-2")
        );
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_ne!(a.path, b.path);
        assert_ne!(a.branch, b.branch);
    }
}
