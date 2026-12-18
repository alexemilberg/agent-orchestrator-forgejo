//! `GET /api/v1/fs/dirs?path=…`: the subfolders of a folder on the daemon's
//! machine, so a client on another computer can pick a project folder there.
//!
//! Ported from the Go daemon (`service/fsbrowser`, `controllers/fs.go`):
//! folders only (symlinks to folders included), dotted names left out, at
//! most [`MAX_ENTRIES`]. A token already lets its holder start agents with
//! shell access, so this reveals nothing new; it serves only what a folder
//! picker needs.

use std::path::{Path, PathBuf};

use axum::Json;
use axum::extract::Query;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use crate::envelope::ApiError;

/// Most entries in one listing.
pub const MAX_ENTRIES: usize = 500;

#[derive(Debug, Default, Deserialize)]
pub struct DirsQuery {
    #[serde(default)]
    path: Option<String>,
}

/// `FSEntry` in the Go OpenAPI spec.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FsEntry {
    pub name: String,
    pub path: String,
    /// The folder has a `.git` entry (a clone or a worktree checkout).
    pub git_repo: bool,
}

/// `ListDirsResponse` in the Go OpenAPI spec.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub path: String,
    /// The listed folder's parent; the folder itself at a filesystem root.
    pub parent: String,
    pub entries: Vec<FsEntry>,
    pub truncated: bool,
}

/// Lists `path`, or the home folder when it is missing or empty.
pub fn list(path: Option<&str>, home: Option<PathBuf>) -> Result<Listing, ApiError> {
    let path = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => home.ok_or_else(|| {
            ApiError::internal("FS_HOME_UNKNOWN", "The daemon's home folder is unknown")
        })?,
    };
    if !path.is_absolute() {
        return Err(ApiError::bad_request(
            "FS_PATH_NOT_ABSOLUTE",
            "path must be absolute on the daemon host",
        ));
    }
    let path = clean(&path);
    let read = std::fs::read_dir(&path).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => {
            ApiError::not_found("FS_NOT_FOUND", "no such directory on the daemon host")
        }
        std::io::ErrorKind::PermissionDenied => ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "FS_FORBIDDEN",
            "the daemon may not read that directory",
        ),
        _ => ApiError::bad_request("FS_NOT_A_DIRECTORY", "not a directory"),
    })?;

    let mut names: Vec<String> = read
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();

    let mut entries = Vec::new();
    let mut truncated = false;
    for name in names {
        let child = path.join(&name);
        // Follows symlinks: a link to a folder is listed, a broken one is not.
        if !std::fs::metadata(&child).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        if entries.len() == MAX_ENTRIES {
            truncated = true;
            break;
        }
        entries.push(FsEntry {
            git_repo: child.join(".git").exists(),
            path: child.to_string_lossy().into_owned(),
            name,
        });
    }
    let parent = path.parent().unwrap_or(&path).to_path_buf();
    Ok(Listing {
        path: path.to_string_lossy().into_owned(),
        parent: parent.to_string_lossy().into_owned(),
        entries,
        truncated,
    })
}

/// Removes `.` and `..` lexically.
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if matches!(
                    out.components().next_back(),
                    Some(std::path::Component::Normal(_))
                ) {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub async fn handler(Query(query): Query<DirsQuery>) -> Result<Json<Listing>, ApiError> {
    let listing =
        tokio::task::spawn_blocking(move || list(query.path.as_deref(), std::env::home_dir()))
            .await
            .map_err(|err| {
                ApiError::internal("FS_LIST_FAILED", format!("Listing failed: {err}"))
            })??;
    Ok(Json(listing))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folders_only_without_dotted_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("beta").join(".git")).unwrap();
        std::fs::create_dir(root.join("alpha")).unwrap();
        std::fs::create_dir(root.join(".hidden")).unwrap();
        std::fs::write(root.join("file.txt"), "x").unwrap();

        let listing = list(Some(&root.to_string_lossy()), None).unwrap();
        let names: Vec<(&str, bool)> = listing
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.git_repo))
            .collect();
        assert_eq!(names, vec![("alpha", false), ("beta", true)]);
        assert_eq!(listing.path, root.to_string_lossy());
        assert_eq!(listing.parent, root.parent().unwrap().to_string_lossy());
        assert!(!listing.truncated);
        assert_eq!(
            listing.entries[0].path,
            root.join("alpha").to_string_lossy()
        );
    }

    #[test]
    fn defaults_to_home_and_cleans_dots() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("a")).unwrap();
        let home = list(None, Some(dir.path().to_path_buf())).unwrap();
        assert_eq!(home.path, dir.path().to_string_lossy());
        let dotted = dir.path().join("a").join("..");
        let cleaned = list(Some(&dotted.to_string_lossy()), None).unwrap();
        assert_eq!(cleaned.path, dir.path().to_string_lossy());
    }

    #[test]
    fn errors_have_the_go_codes() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            list(Some("relative/path"), None).unwrap_err().code,
            "FS_PATH_NOT_ABSOLUTE"
        );
        let missing = dir.path().join("missing");
        assert_eq!(
            list(Some(&missing.to_string_lossy()), None)
                .unwrap_err()
                .code,
            "FS_NOT_FOUND"
        );
        let file = dir.path().join("f");
        std::fs::write(&file, "x").unwrap();
        let err = list(Some(&file.to_string_lossy()), None).unwrap_err();
        assert!(
            matches!(err.code, "FS_NOT_A_DIRECTORY" | "FS_NOT_FOUND"),
            "{}",
            err.code
        );
    }

    #[test]
    fn truncates_at_the_cap() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..=MAX_ENTRIES {
            std::fs::create_dir(dir.path().join(format!("d{i:04}"))).unwrap();
        }
        let listing = list(Some(&dir.path().to_string_lossy()), None).unwrap();
        assert_eq!(listing.entries.len(), MAX_ENTRIES);
        assert!(listing.truncated);
    }
}
