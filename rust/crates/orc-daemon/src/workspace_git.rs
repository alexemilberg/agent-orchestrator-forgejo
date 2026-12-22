//! What git says about a chat's folder, for the desktop's Changes panel:
//!
//! - `GET /api/v1/sessions/{id}/workspace/git`: the uncommitted files, and the
//!   commits the chat's base branch does not have (what a pull request would
//!   list).
//! - `GET /api/v1/sessions/{id}/workspace/git/file?path=`: one uncommitted
//!   file's text at `HEAD` and now.
//!
//! Only reads: no fetch, and no optional locks, so it never gets in the way of
//! the agent's own git commands. The base is as fresh as the last fetch.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::git;

const TIMEOUT: Duration = Duration::from_secs(30);
/// The most files and commits listed; the totals count them all.
const MAX_FILES: usize = 500;
const MAX_COMMITS: usize = 200;
/// A file with more text than this on either side is not sent, and an
/// untracked one is listed without a line count.
const MAX_FILE_TEXT: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Base {
    /// A full ref (`refs/remotes/origin/main`), or a commit when the ref is gone.
    #[serde(rename = "ref")]
    pub reference: String,
    pub sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    /// Relative to the folder, with forward slashes.
    pub path: String,
    /// Where a renamed file was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    /// `added`, `modified`, `deleted`, `renamed`, `untracked` or `conflicted`.
    pub status: &'static str,
    /// Absent for a binary file, or one too large to count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub additions: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
    pub author: String,
    /// When it was committed (ISO 8601).
    pub at: String,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    /// The branch checked out now; absent on a detached HEAD.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// What the commits are compared with; absent when nothing is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<Base>,
    pub files: Vec<ChangedFile>,
    pub files_total: usize,
    /// Newest first.
    pub commits: Vec<Commit>,
    pub commits_total: usize,
}

/// One uncommitted file's text before and after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    pub path: String,
    /// As in [`ChangedFile`]; absent when the file has no uncommitted change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<&'static str>,
    /// The text at `HEAD`; absent for a new file, or when omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_text: Option<String>,
    /// The text now; absent for a deleted file, or when omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_text: Option<String>,
    /// Binary, too large, or not a regular file.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub omitted: bool,
}

/// The folder's uncommitted files and its commits past the base.
/// `base_ref` and `base_sha` are where the chat's branch started (may be empty).
pub async fn overview(dir: &Path, base_ref: &str, base_sha: &str) -> Result<Overview, String> {
    let (files, branch, base) = tokio::join!(
        status(dir),
        git::output(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]),
        find_base(dir, base_ref, base_sha),
    );
    let mut files = files?;
    let files_total = files.len();
    files.truncate(MAX_FILES);
    count_lines(dir, &mut files).await;
    let (commits, commits_total) = match &base {
        Some(base) => commits(dir, &base.sha).await?,
        None => (Vec::new(), 0),
    };
    Ok(Overview {
        branch,
        base,
        files,
        files_total,
        commits,
        commits_total,
    })
}

/// One file's uncommitted change. Only a path git lists as changed is read.
pub async fn file_change(dir: &Path, path: &str) -> Result<FileChange, String> {
    let found = status(dir).await?.into_iter().find(|f| f.path == path);
    let mut out = FileChange {
        path: path.to_string(),
        status: None,
        old_text: None,
        new_text: None,
        omitted: false,
    };
    let Some(file) = found else {
        return Ok(out);
    };
    out.status = Some(file.status);

    let before = file.old_path.as_deref().unwrap_or(path);
    let object = format!("HEAD:{before}");
    // Not at HEAD: a new file.
    let old = match git::output(dir, &["cat-file", "-s", &object]).await {
        None => Ok(None),
        Some(size) if size.parse().is_ok_and(|n: usize| n <= MAX_FILE_TEXT) => {
            match git::run_raw(dir, &["cat-file", "blob", &object], TIMEOUT).await {
                Ok(bytes) => text(bytes).map(Some),
                Err(_) => Err(()),
            }
        }
        Some(_) => Err(()),
    };
    let full = dir.join(path);
    let new = tokio::task::spawn_blocking(move || match std::fs::symlink_metadata(&full) {
        Err(_) => Ok(None),
        Ok(_) => read_small(&full).map(Some).ok_or(()),
    })
    .await
    .unwrap_or(Err(()));
    match (old, new) {
        (Ok(old), Ok(new)) => {
            out.old_text = old;
            out.new_text = new;
        }
        _ => out.omitted = true,
    }
    Ok(out)
}

/// A regular text file of at most [`MAX_FILE_TEXT`]. A link is never followed:
/// it may lead out of the folder.
fn read_small(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_TEXT as u64 {
        return None;
    }
    text(std::fs::read(path).ok()?).ok()
}

/// The bytes as text, unless they look binary (as git decides: a NUL byte).
fn text(bytes: Vec<u8>) -> Result<String, ()> {
    if bytes.contains(&0) {
        return Err(());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// What the branch is compared with: the branch it started from as last
/// fetched, else the commit it started from, else the remote's default branch.
async fn find_base(dir: &Path, base_ref: &str, base_sha: &str) -> Option<Base> {
    // `HEAD` (a chat started from a detached HEAD) means another commit by now.
    let base_ref = if base_ref == "HEAD" { "" } else { base_ref };
    for reference in [base_ref, base_sha, "refs/remotes/origin/HEAD"] {
        if reference.is_empty() {
            continue;
        }
        let commit = format!("{reference}^{{commit}}");
        if let Some(sha) = git::output(dir, &["rev-parse", "--verify", "--quiet", &commit]).await {
            return Some(Base {
                reference: reference.to_string(),
                sha,
            });
        }
    }
    None
}

async fn status(dir: &Path) -> Result<Vec<ChangedFile>, String> {
    let out = git::run(
        dir,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "-z",
            "--untracked-files=all",
            "--find-renames",
        ],
        TIMEOUT,
    )
    .await?;
    Ok(parse_status(&out))
}

/// `git status --porcelain=v2 -z`, by path.
fn parse_status(out: &str) -> Vec<ChangedFile> {
    let mut files: BTreeMap<String, ChangedFile> = BTreeMap::new();
    let mut entries = out.split('\0');
    while let Some(entry) = entries.next() {
        let Some((kind, rest)) = entry.split_once(' ') else {
            continue;
        };
        // How many space-separated fields come before the path.
        let fields = match kind {
            "1" => 7,
            "2" => 8,
            "u" => 9,
            "?" => 0,
            _ => continue,
        };
        let Some(path) = rest.splitn(fields + 1, ' ').nth(fields) else {
            continue;
        };
        let old_path = (kind == "2")
            .then(|| entries.next().map(str::to_string))
            .flatten();
        let xy = rest.get(..2).unwrap_or("");
        let mut status = match kind {
            "u" => "conflicted",
            "?" => "untracked",
            _ if xy.ends_with('D') => "deleted",
            // A copy is a new file.
            _ if xy.contains('A') || xy.contains('C') => "added",
            _ if xy.contains('R') => "renamed",
            _ if xy.contains('D') => "deleted",
            _ => "modified",
        };
        // Removed from the index but still on disk: listed twice.
        if status == "untracked" && files.contains_key(path) {
            status = "modified";
        }
        files.insert(
            path.to_string(),
            ChangedFile {
                path: path.to_string(),
                old_path: old_path.filter(|_| status == "renamed"),
                status,
                additions: None,
                deletions: None,
            },
        );
    }
    files.into_values().collect()
}

/// Fills in each file's added and removed lines against `HEAD`.
async fn count_lines(dir: &Path, files: &mut [ChangedFile]) {
    if files.is_empty() {
        return;
    }
    // Fails in a repository without a commit; the files then have no counts.
    let counts = git::run(
        dir,
        &[
            "--no-optional-locks",
            "diff",
            "--numstat",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
            "--find-renames",
            "HEAD",
        ],
        TIMEOUT,
    )
    .await
    .map(|out| parse_numstat(&out))
    .unwrap_or_default();
    let mut untracked = Vec::new();
    for (i, file) in files.iter_mut().enumerate() {
        if let Some((additions, deletions)) = counts.get(&file.path) {
            (file.additions, file.deletions) = (Some(*additions), Some(*deletions));
        } else if file.status == "untracked" {
            untracked.push((i, dir.join(&file.path)));
        }
    }
    let counted = tokio::task::spawn_blocking(move || {
        untracked
            .into_iter()
            .filter_map(|(i, path)| Some((i, read_small(&path)?.lines().count() as u64)))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    for (i, lines) in counted {
        (files[i].additions, files[i].deletions) = (Some(lines), Some(0));
    }
}

/// `git diff --numstat -z`: lines added and removed by (new) path. Binary
/// files (`-`) are left out.
fn parse_numstat(out: &str) -> HashMap<String, (u64, u64)> {
    let mut counts = HashMap::new();
    let mut entries = out.split('\0');
    while let Some(entry) = entries.next() {
        let mut fields = entry.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        // A rename has an empty path here, then the old and the new one.
        let path = if path.is_empty() {
            entries.next();
            entries.next().unwrap_or("")
        } else {
            path
        };
        if let (Ok(added), Ok(removed)) = (added.parse(), removed.parse()) {
            counts.insert(path.to_string(), (added, removed));
        }
    }
    counts
}

/// The commits on `HEAD` that `base` does not have, newest first, and how many there are.
async fn commits(dir: &Path, base: &str) -> Result<(Vec<Commit>, usize), String> {
    let range = format!("{base}..HEAD");
    let limit = format!("--max-count={MAX_COMMITS}");
    let out = git::run(
        dir,
        &[
            "log",
            &limit,
            "--no-show-signature",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--numstat",
            "--format=%x1e%H%x1f%an%x1f%cI%x1f%s",
            &range,
            "--",
        ],
        TIMEOUT,
    )
    .await?;
    let commits = parse_log(&out);
    let total = if commits.len() < MAX_COMMITS {
        commits.len()
    } else {
        git::output(dir, &["rev-list", "--count", &range, "--"])
            .await
            .and_then(|n| n.parse().ok())
            .unwrap_or(commits.len())
    };
    Ok((commits, total))
}

fn parse_log(out: &str) -> Vec<Commit> {
    out.split('\x1e')
        .filter_map(|record| {
            let mut lines = record.lines();
            let mut fields = lines.next()?.splitn(4, '\x1f');
            let mut commit = Commit {
                sha: fields.next()?.to_string(),
                author: fields.next()?.to_string(),
                at: fields.next()?.to_string(),
                subject: fields.next()?.to_string(),
                additions: 0,
                deletions: 0,
            };
            for line in lines {
                let mut counts = line.split('\t').map(|n| n.parse::<u64>().unwrap_or(0));
                commit.additions += counts.next().unwrap_or(0);
                commit.deletions += counts.next().unwrap_or(0);
            }
            Some(commit)
        })
        .collect()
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
                "core.autocrlf=false",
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

    fn write(dir: &Path, file: &str, text: &str) {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A repository on `work`, branched from `trunk` with a few files.
    fn repo() -> (tempfile::TempDir, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();
        git(&dir, &["init", "-q", "-b", "trunk"]);
        write(&dir, "a.txt", "one\ntwo\n");
        write(&dir, "gone.txt", "bye\n");
        write(&dir, "old name.txt", "1\n2\n3\n4\n5\n");
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        git(&dir, &["checkout", "-q", "-b", "work"]);
        (tmp, dir)
    }

    #[tokio::test]
    async fn lists_uncommitted_files_with_their_counts() {
        let (_tmp, dir) = repo();
        write(&dir, "a.txt", "one\n2\nthree\n");
        std::fs::remove_file(dir.join("gone.txt")).unwrap();
        git(&dir, &["mv", "old name.txt", "new name.txt"]);
        write(&dir, "staged.txt", "x\n");
        git(&dir, &["add", "staged.txt"]);
        write(&dir, "sub/fresh.txt", "x\ny\n");
        write(&dir, "blob.bin", "a\0b");

        let o = overview(&dir, "refs/heads/trunk", "").await.unwrap();
        assert_eq!(o.branch.as_deref(), Some("work"));
        let files: Vec<_> = o
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.status, f.additions, f.deletions))
            .collect();
        assert_eq!(
            files,
            [
                ("a.txt", "modified", Some(2), Some(1)),
                ("blob.bin", "untracked", None, None),
                ("gone.txt", "deleted", Some(0), Some(1)),
                ("new name.txt", "renamed", Some(0), Some(0)),
                ("staged.txt", "added", Some(1), Some(0)),
                ("sub/fresh.txt", "untracked", Some(2), Some(0)),
            ]
        );
        assert_eq!(o.files[3].old_path.as_deref(), Some("old name.txt"));
        assert_eq!((o.files_total, o.commits_total), (6, 0));
    }

    #[tokio::test]
    async fn lists_the_commits_the_base_does_not_have() {
        let (_tmp, dir) = repo();
        let start = git(&dir, &["rev-parse", "HEAD"]);
        write(&dir, "a.txt", "one\n");
        git(&dir, &["commit", "-qam", "first: cut a line"]);
        write(&dir, "b.txt", "1\n2\n");
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "second"]);
        // The base moves on and is merged in: its commit is not the chat's.
        git(&dir, &["checkout", "-q", "trunk"]);
        write(&dir, "c.txt", "c\n");
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "on trunk"]);
        git(&dir, &["checkout", "-q", "work"]);
        git(&dir, &["merge", "-q", "--no-edit", "trunk"]);

        let o = overview(&dir, "refs/heads/trunk", &start).await.unwrap();
        let mut subjects: Vec<_> = o.commits.iter().map(|c| c.subject.as_str()).collect();
        assert!(subjects.remove(0).starts_with("Merge branch 'trunk'"));
        assert_eq!(subjects, ["second", "first: cut a line"]);
        assert_eq!((o.commits[1].additions, o.commits[1].deletions), (2, 0));
        assert_eq!((o.commits[2].additions, o.commits[2].deletions), (0, 1));
        assert_eq!(o.commits[1].author, "orcd");
        assert_eq!(o.commits_total, 3);
        assert!(o.files.is_empty());

        // The branch it started from is gone: compared with the commit instead.
        let o = overview(&dir, "refs/heads/nope", &start).await.unwrap();
        assert_eq!(o.base.unwrap().reference, start);
        assert_eq!(o.commits_total, 4);
        // Nothing to compare with.
        let o = overview(&dir, "", "").await.unwrap();
        assert_eq!((o.base, o.commits_total), (None, 0));
    }

    #[tokio::test]
    async fn reads_one_uncommitted_file() {
        let (_tmp, dir) = repo();
        write(&dir, "a.txt", "  one\n\n");
        write(&dir, "blob.bin", "a\0b");
        git(&dir, &["mv", "old name.txt", "new.txt"]);
        std::fs::remove_file(dir.join("gone.txt")).unwrap();

        let a = file_change(&dir, "a.txt").await.unwrap();
        assert_eq!(a.status, Some("modified"));
        assert_eq!(a.old_text.as_deref(), Some("one\ntwo\n"));
        assert_eq!(a.new_text.as_deref(), Some("  one\n\n"), "kept as it is");
        let moved = file_change(&dir, "new.txt").await.unwrap();
        assert_eq!(moved.old_text, moved.new_text);
        assert!(moved.old_text.is_some());
        let gone = file_change(&dir, "gone.txt").await.unwrap();
        assert_eq!((gone.status, gone.new_text), (Some("deleted"), None));
        assert!(file_change(&dir, "blob.bin").await.unwrap().omitted);

        // Not a changed file of this folder: nothing is read.
        for path in ["../secret", "nope.txt", ".git/config"] {
            let none = file_change(&dir, path).await.unwrap();
            assert_eq!((none.status, none.new_text), (None, None), "{path}");
        }
    }

    #[tokio::test]
    async fn a_repository_without_a_commit_still_lists_its_files() {
        let tmp = tempfile::tempdir().unwrap();
        git(tmp.path(), &["init", "-q", "-b", "trunk"]);
        write(tmp.path(), "a.txt", "a\n");
        let o = overview(tmp.path(), "", "").await.unwrap();
        assert_eq!(o.files.len(), 1);
        assert_eq!(o.branch.as_deref(), Some("trunk"));
    }
}
