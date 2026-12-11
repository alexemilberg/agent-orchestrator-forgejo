//! `orcd move-home`: moves orc's state from the folder earlier builds used
//! (`~/.ao/rust`) to `~/.orc`, once.
//!
//! Both folders have the same layout (the daemon home, `dev/`, `electron/`,
//! `updater/`), so the whole tree is renamed in one step. What the rename
//! leaves pointing at the old place is then fixed:
//!
//! - each database's chats' workspace paths;
//! - each chat worktree's git links (`git worktree repair`, which also fixes
//!   the repository's link back to it);
//! - Claude Code's transcript folders, which it names after the working
//!   directory, so a chat resumes in its moved worktree.
//!
//! It refuses while a daemon holds either home's lock. The desktop app runs it
//! on start-up, before Electron opens its profile under the moved folder.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

/// Where earlier builds kept orc's state.
pub fn earlier_root(user_home: &Path) -> PathBuf {
    user_home.join(".ao").join("rust")
}

/// What a move did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Moved {
    pub chats: usize,
    pub worktrees: usize,
    pub transcripts: usize,
}

/// Moves `from` to `to` when `to` does not exist yet and `from` does.
/// Returns `None` when there was nothing to move. `claude_projects` is Claude
/// Code's `projects` folder, if it has one.
pub fn move_home(from: &Path, to: &Path, claude_projects: Option<&Path>) -> Result<Option<Moved>> {
    if to.symlink_metadata().is_ok() || !from.is_dir() {
        return Ok(None);
    }
    let homes = |root: &Path| [root.to_path_buf(), root.join("dev")];
    for home in homes(from) {
        ensure_stopped(&home)?;
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    std::fs::rename(from, to)
        .with_context(|| format!("move {} to {}", from.display(), to.display()))?;

    let mut moved = Moved::default();
    for home in homes(to) {
        let data = home.join("data");
        for name in ["orc.db", "aors.db"] {
            let db = data.join(name);
            if db.is_file() {
                moved.chats += orc_store::rebase_workspace_paths(&db, from, to)?;
            }
        }
        for worktree in worktrees(&data.join("worktrees")) {
            if let Err(err) = repair_worktree(&worktree) {
                eprintln!(
                    "orcd: could not repair the worktree {}: {err:#}",
                    worktree.display()
                );
            } else {
                moved.worktrees += 1;
            }
            let (Some(projects), Ok(rest)) = (claude_projects, worktree.strip_prefix(to)) else {
                continue;
            };
            let old = projects.join(transcript_folder(&from.join(rest)));
            let new = projects.join(transcript_folder(&worktree));
            if old.is_dir() && !new.exists() {
                std::fs::rename(&old, &new)
                    .with_context(|| format!("move {} to {}", old.display(), new.display()))?;
                moved.transcripts += 1;
            }
        }
    }
    Ok(Some(moved))
}

/// Fails if a daemon (of this build or an earlier one) holds `home`'s lock.
fn ensure_stopped(home: &Path) -> Result<()> {
    for name in ["orc.lock", "aors.lock"] {
        let path = home.join(name);
        let Ok(file) = File::options().write(true).open(&path) else {
            continue;
        };
        match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
            }
            Err(TryLockError::WouldBlock) => bail!(
                "orc is still running for {}; quit it (and any `orcd serve`) and try again",
                home.display()
            ),
            Err(TryLockError::Error(err)) => {
                return Err(err).with_context(|| format!("lock {}", path.display()));
            }
        }
    }
    Ok(())
}

/// The chat worktrees under `<data>/worktrees`: `<project>/<chat>` folders
/// with a `.git` file.
fn worktrees(root: &Path) -> Vec<PathBuf> {
    let dirs = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut found: Vec<PathBuf> = dirs(root)
        .iter()
        .flat_map(|project| dirs(project))
        .filter(|chat| chat.join(".git").is_file())
        .collect();
    found.sort();
    found
}

fn repair_worktree(dir: &Path) -> Result<()> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["worktree", "repair"])
        .output()
        .context("run git")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Claude Code's folder name for a working directory.
fn transcript_folder(cwd: &Path) -> String {
    orc_claude::transcript::sanitize(&cwd.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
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
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A canonical path git will accept. `canonicalize` resolves symlinks
    /// (on macOS `/var` is `/private/var`, so git's recorded path would not
    /// match the one we handed it). On Windows it also adds the `\\?\`
    /// prefix, which `git worktree add` rejects (`//?/C:/...`: Invalid
    /// argument).
    fn git_path(path: &Path) -> PathBuf {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let Some(text) = path.to_str() else {
            return path;
        };
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{rest}"))
        } else if let Some(rest) = text.strip_prefix(r"\\?\") {
            PathBuf::from(rest)
        } else {
            path
        }
    }

    #[test]
    fn moves_the_tree_and_fixes_what_pointed_into_it() {
        let dir = tempfile::tempdir().unwrap();
        let base = git_path(dir.path());
        let from = base.join("old");
        let to = base.join("new");
        let repo = base.join("repo");
        let projects = base.join("claude-projects");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);

        // A dev home with a chat worktree, a database pointing at it, a
        // Claude Code transcript for it, and an Electron profile beside.
        let home = from.join("dev");
        let worktree = home.join("data").join("worktrees").join("p").join("p-1");
        std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "p-1",
                worktree.to_str().unwrap(),
            ],
        );
        std::fs::create_dir_all(from.join("electron")).unwrap();
        let db = home.join("data").join("orc.db");
        let store = orc_store::Store::open(&db).unwrap();
        drop(store);
        {
            let conn = rusqlite_conn(&db);
            conn.execute(
                "INSERT INTO sessions (id, project_id, number, harness, workspace_path,
                    activity_state, created_at, updated_at, last_activity_at)
                 VALUES ('p-1', 'p', 1, 'claude-code', ?1, 'idle', 't', 't', 't')",
                [worktree.to_str().unwrap()],
            )
            .unwrap();
        }
        let transcripts = projects.join(transcript_folder(&worktree));
        std::fs::create_dir_all(&transcripts).unwrap();

        let moved = move_home(&from, &to, Some(&projects)).unwrap().unwrap();
        assert_eq!(
            moved,
            Moved {
                chats: 1,
                worktrees: 1,
                transcripts: 1
            }
        );
        assert!(!from.exists());
        assert!(to.join("electron").is_dir());

        let new_worktree = to.join("dev/data/worktrees/p/p-1");
        let conn = rusqlite_conn(&to.join("dev/data/orc.db"));
        let saved: String = conn
            .query_row("SELECT workspace_path FROM sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(Path::new(&saved), new_worktree);
        // Both directions of the worktree link work again.
        git(&new_worktree, &["status", "--short"]);
        let list = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["worktree", "list", "--porcelain"])
            .output()
            .unwrap();
        let list = String::from_utf8_lossy(&list.stdout);
        // Git for Windows prints the worktree with `/`, even when we passed `\`.
        let as_git = |p: &str| p.replace('\\', "/");
        assert!(
            as_git(&list).contains(&as_git(new_worktree.to_str().unwrap())),
            "{list}"
        );
        assert!(projects.join(transcript_folder(&new_worktree)).is_dir());

        // Once moved, there is nothing left to do.
        assert_eq!(move_home(&from, &to, Some(&projects)).unwrap(), None);
    }

    #[test]
    fn refuses_while_a_daemon_runs() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("old");
        let to = dir.path().join("new");
        std::fs::create_dir_all(&from).unwrap();
        let lock = File::create(from.join("aors.lock")).unwrap();
        lock.try_lock().unwrap();

        let err = move_home(&from, &to, None).unwrap_err();
        assert!(err.to_string().contains("still running"), "{err}");
        assert!(from.is_dir());
        assert!(!to.exists());
    }

    fn rusqlite_conn(db: &Path) -> rusqlite::Connection {
        rusqlite::Connection::open(db).unwrap()
    }
}
