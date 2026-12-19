//! Projects: `GET/POST /api/v1/projects`, `GET/DELETE /api/v1/projects/{id}`.
//!
//! Ported from the Go daemon (`backend/internal/service/project`): same JSON
//! shapes, error codes and rules for ids, display names, session prefixes and
//! duplicate paths; cloning is in [`crate::clone`]. Not yet supported:
//! workspace projects, per-project config, settings updates.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use chrono::Utc;
use orc_store::{NewEvent, ProjectRecord, Store};
use serde::{Deserialize, Serialize};
use serde_json::json;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::envelope::ApiError;
use crate::git;

/// Longest display name, in characters (Go: `maxDisplayNameLen`).
pub const MAX_DISPLAY_NAME_LEN: usize = 100;
/// The agent new projects report until per-project agents exist.
pub const DEFAULT_AGENT: &str = "claude-code";
/// Reported when no default branch is known (Go: `domain.DefaultBranchAuto`).
pub const DEFAULT_BRANCH_AUTO: &str = "auto";
const KIND_SINGLE_REPO: &str = "single_repo";

pub const EVENT_PROJECT_CREATED: &str = "project_created";
pub const EVENT_PROJECT_REMOVED: &str = "project_removed";

// ── Wire types ──────────────────────────────────────────────────────────────

/// `ProjectSummary` in the Go OpenAPI spec.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub path: String,
    pub kind: String,
    pub session_prefix: String,
    pub folder_missing: bool,
}

/// `Project` in the Go OpenAPI spec.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub path: String,
    pub repo: String,
    pub default_branch: String,
    pub folder_missing: bool,
    pub agent: String,
}

/// `AddProjectInput` in the Go OpenAPI spec.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddProjectInput {
    /// Missing reads as empty, which is `PATH_REQUIRED` (as Go).
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub as_workspace: bool,
    #[serde(default)]
    pub clone_preparation_id: String,
    #[serde(default)]
    pub config: Option<serde_json::Value>,
}

// ── Service ─────────────────────────────────────────────────────────────────

pub struct Projects {
    store: Store,
    /// Serialises adds: the duplicate checks and the insert must not interleave.
    pub(crate) add_lock: tokio::sync::Mutex<()>,
    /// The daemon's home (`ORC_HOME`): clones go to its `repos` folder by
    /// default, and nothing is cloned anywhere else inside it.
    pub(crate) orc_home: PathBuf,
}

impl Projects {
    pub fn new(store: Store, orc_home: PathBuf) -> Self {
        Self {
            store,
            add_lock: tokio::sync::Mutex::new(()),
            orc_home,
        }
    }

    /// Whether an active project is registered at `path`.
    pub(crate) async fn is_registered(&self, path: &Path) -> Result<bool, ApiError> {
        let active = self.store.list_projects(false).await.map_err(load_failed)?;
        Ok(active.iter().any(|p| same_folder(Path::new(&p.path), path)))
    }

    pub async fn list(&self) -> Result<Vec<ProjectSummary>, ApiError> {
        let rows = self.store.list_projects(false).await.map_err(|e| {
            ApiError::internal_cause("PROJECTS_LIST_FAILED", "Failed to load projects", &e)
        })?;
        Ok(rows
            .into_iter()
            .map(|row| ProjectSummary {
                session_prefix: resolve_session_prefix(&row),
                folder_missing: !is_dir(Path::new(&row.path)),
                name: display_name(&row),
                id: row.id,
                path: row.path,
                kind: row.kind,
            })
            .collect())
    }

    pub async fn get(&self, id: &str) -> Result<Project, ApiError> {
        validate_project_id(id)?;
        let row = self.load(id).await?;
        match row {
            Some(row) if row.archived_at.is_none() => Ok(project_from_row(row).await),
            _ => Err(project_not_found()),
        }
    }

    pub async fn add(&self, input: AddProjectInput) -> Result<Project, ApiError> {
        if input.as_workspace {
            return Err(not_supported("Workspace projects are not supported yet."));
        }
        if input.config.is_some() {
            return Err(not_supported("Project configuration is not supported yet."));
        }

        let path = normalize_path(&input.path, std::env::home_dir())?;
        // A prepared clone is registered only by the preparation that made it.
        let preparation_id = input.clone_preparation_id.trim();
        if !preparation_id.is_empty() {
            let owner = crate::clone::read_marker(&path).ok().flatten();
            if !owner.is_some_and(|id| crate::clone::same_preparation_id(&id, preparation_id)) {
                return Err(ApiError::conflict(
                    "CLONE_PREPARATION_MISMATCH",
                    "This checkout belongs to a different clone preparation.",
                )
                .with_details(json!({ "path": path.to_string_lossy() })));
            }
        }
        let explicit_id = input
            .project_id
            .as_deref()
            .map(str::trim)
            .map(str::to_string);
        let mut id = explicit_id
            .clone()
            .unwrap_or_else(|| default_project_id(&path));
        validate_project_id(&id)?;

        let name = match input.name.as_deref().map(str::trim) {
            Some(n) if n.chars().count() > MAX_DISPLAY_NAME_LEN => {
                return Err(ApiError::bad_request(
                    "DISPLAY_NAME_TOO_LONG",
                    format!("Display name must be {MAX_DISPLAY_NAME_LEN} characters or fewer"),
                ));
            }
            Some(n) if !n.is_empty() => Some(n.to_string()),
            _ => None,
        };

        let _guard = self.add_lock.lock().await;

        let active = self.store.list_projects(false).await.map_err(load_failed)?;
        let archived = self.store.list_projects(true).await.map_err(load_failed)?;
        let path_str = path.to_string_lossy().into_owned();

        if let Some(existing) = active
            .iter()
            .find(|p| same_folder(Path::new(&p.path), &path))
        {
            let suggested = self.suggest_id(&id).await?;
            return Err(ApiError::conflict(
                "PATH_ALREADY_REGISTERED",
                "A project at this path is already registered",
            )
            .with_details(json!({
                "existingProjectId": existing.id,
                "suggestedProjectId": suggested,
            })));
        }

        if let Some(existing) = self.load(&id).await?
            && existing.archived_at.is_none()
            && existing.path != path_str
        {
            if explicit_id.is_some() {
                let suggested = self.suggest_id(&id).await?;
                return Err(ApiError::conflict(
                    "ID_ALREADY_REGISTERED",
                    "A project with this id is already registered for a different path",
                )
                .with_details(json!({
                    "existingProjectId": existing.id,
                    "suggestedProjectId": suggested,
                })));
            }
            // A derived id collided: pick the next free one. Explicit ids keep
            // their conflict, so the user's choice is never silently rewritten.
            id = self.suggest_id(&id).await?;
        }

        // The three probes are independent git processes; run them together.
        let (top_level, head, origin) = tokio::join!(
            git::output(&path, &["rev-parse", "--show-toplevel"]),
            git::output(&path, &["rev-parse", "--verify", "HEAD"]),
            git::output(&path, &["remote", "get-url", "origin"]),
        );
        let is_repo_root = top_level.is_some_and(|top| same_folder(Path::new(&top), &path));
        if !is_repo_root {
            return Err(ApiError::bad_request(
                "NOT_A_GIT_REPO",
                "orc needs a Git repository with an initial commit before it can create agent workspaces.",
            ));
        }
        if head.is_none() {
            return Err(ApiError::bad_request(
                "PROJECT_UNBORN",
                "orc needs a Git repository with an initial commit before it can create agent workspaces.",
            )
            .with_details(json!({
                "path": path_str,
                "suggestedFix": "Run `git commit --allow-empty -m \"initial commit\"` in this folder, then try again.",
            })));
        }

        // A returning (archived) id keeps the prefix its branches still carry;
        // a new id gets an explicit prefix only when the derived one is taken.
        let session_prefix = match archived.iter().find(|p| p.id == id) {
            Some(prior) => prior.session_prefix.clone(),
            None => {
                let all: Vec<&ProjectRecord> = active.iter().chain(archived.iter()).collect();
                let unique = unique_session_prefix(&id, &all);
                if unique == session_prefix(&id) {
                    String::new()
                } else {
                    unique
                }
            }
        };

        let record = ProjectRecord {
            display_name: name.unwrap_or_else(|| id.clone()),
            id: id.clone(),
            path: path_str.clone(),
            kind: KIND_SINGLE_REPO.into(),
            repo_origin_url: origin.unwrap_or_default(),
            session_prefix,
            registered_at: Utc::now(),
            archived_at: None,
        };
        let event = NewEvent {
            project_id: id.clone(),
            session_id: None,
            event_type: EVENT_PROJECT_CREATED,
            payload: json!({ "projectId": id, "name": record.display_name, "path": path_str }),
        };
        self.store
            .upsert_project(record.clone(), event)
            .await
            .map_err(|e| {
                ApiError::internal_cause("PROJECT_ADD_FAILED", "Failed to register project", &e)
            })?;
        if !preparation_id.is_empty() {
            // Registered: orc no longer owns the checkout's cleanup.
            crate::clone::remove_marker(&path);
        }
        Ok(project_from_row(record).await)
    }

    pub async fn remove(&self, id: &str) -> Result<(), ApiError> {
        validate_project_id(id)?;
        let event = NewEvent {
            project_id: id.to_string(),
            session_id: None,
            event_type: EVENT_PROJECT_REMOVED,
            payload: json!({ "projectId": id }),
        };
        match self.store.archive_project(id, Utc::now(), event).await {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(project_not_found()),
            Err(e) => Err(ApiError::internal_cause(
                "PROJECT_REMOVE_FAILED",
                "Failed to remove project",
                &e,
            )),
        }
    }

    async fn load(&self, id: &str) -> Result<Option<ProjectRecord>, ApiError> {
        self.store.get_project(id).await.map_err(load_failed)
    }

    /// `base1`, `base2`, ...: the first id no project (active or archived) has.
    async fn suggest_id(&self, base: &str) -> Result<String, ApiError> {
        for i in 1.. {
            let candidate = format!("{base}{i}");
            if self.load(&candidate).await?.is_none() {
                return Ok(candidate);
            }
        }
        unreachable!()
    }
}

fn load_failed(e: anyhow::Error) -> ApiError {
    ApiError::internal_cause("PROJECT_LOAD_FAILED", "Failed to load project", &e)
}

fn project_not_found() -> ApiError {
    ApiError::not_found("PROJECT_NOT_FOUND", "Unknown project")
}

fn not_supported(message: &str) -> ApiError {
    ApiError::bad_request("NOT_SUPPORTED", message)
}

async fn project_from_row(row: ProjectRecord) -> Project {
    let path = PathBuf::from(&row.path);
    let folder_missing = !is_dir(&path);
    let default_branch = if folder_missing {
        DEFAULT_BRANCH_AUTO.to_string()
    } else {
        resolve_default_branch(&path).await
    };
    Project {
        name: display_name(&row),
        id: row.id,
        kind: row.kind,
        path: row.path,
        repo: row.repo_origin_url,
        default_branch,
        folder_missing,
        agent: DEFAULT_AGENT.into(),
    }
}

/// Only authoritative local metadata: the cached remote HEAD. Never the
/// checked-out branch, never a guess (as the Go daemon).
async fn resolve_default_branch(path: &Path) -> String {
    git::output(
        path,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    )
    .await
    .and_then(|r| r.split_once('/').map(|(_, branch)| branch.to_string()))
    .filter(|b| !b.is_empty())
    .unwrap_or_else(|| DEFAULT_BRANCH_AUTO.to_string())
}

fn display_name(row: &ProjectRecord) -> String {
    if row.display_name.trim().is_empty() {
        row.id.clone()
    } else {
        row.display_name.clone()
    }
}

pub fn is_dir(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_dir())
}

/// Same folder: the same path, or two paths that resolve to the same place
/// (symlinks, case on case-insensitive file systems, `C:/x` vs `C:\x`).
fn same_folder(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

// ── Rules ported from the Go service ────────────────────────────────────────

/// Trims, expands `~`, makes absolute and removes `.`/`..` lexically.
pub fn normalize_path(raw: &str, home: Option<PathBuf>) -> Result<PathBuf, ApiError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(ApiError::bad_request(
            "PATH_REQUIRED",
            "Repository path is required",
        ));
    }
    let expanded = if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
        let home = home.ok_or_else(|| {
            ApiError::bad_request("INVALID_PATH", "Repository path could not be expanded")
        })?;
        if raw == "~" {
            home
        } else {
            home.join(&raw[2..])
        }
    } else {
        PathBuf::from(raw)
    };
    let absolute = std::path::absolute(&expanded)
        .map_err(|_| ApiError::bad_request("INVALID_PATH", "Repository path is invalid"))?;
    Ok(clean(&absolute))
}

fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// A valid id from the folder name: lower case, accents folded ("café" →
/// "cafe"), each run of other characters becomes one "-" ("app (v2)" →
/// "app-v2"), falling back to "project".
pub fn default_project_id(path: &Path) -> String {
    let base = path
        .file_name()
        .map(|s| s.to_string_lossy().trim().to_lowercase())
        .unwrap_or_default();
    let mut id = String::new();
    for c in base.nfd() {
        if is_combining_mark(c) {
            continue;
        }
        if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') {
            id.push(c);
        } else if !id.ends_with('-') {
            id.push('-');
        }
    }
    while id.contains("..") {
        id = id.replace("..", ".");
    }
    let id = id
        .trim_start_matches(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .trim_end_matches('-');
    if id.is_empty() {
        "project".into()
    } else {
        id.into()
    }
}

/// `^[A-Za-z0-9][A-Za-z0-9._-]*$`, without `..`, `/` or `\`: ids become
/// branch names and storage paths.
pub fn validate_project_id(id: &str) -> Result<(), ApiError> {
    let mut chars = id.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && !id.contains("..");
    if valid {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "INVALID_PROJECT_ID",
            "Project id failed storage-path validation",
        ))
    }
}

/// The id, cut to 12 characters (ids are ASCII).
pub fn session_prefix(id: &str) -> String {
    if id.is_empty() {
        "orc".into()
    } else {
        id.chars().take(12).collect()
    }
}

pub fn resolve_session_prefix(row: &ProjectRecord) -> String {
    let explicit = row.session_prefix.trim();
    if explicit.is_empty() {
        session_prefix(&row.id)
    } else {
        explicit.into()
    }
}

/// The derived prefix, or the whole id when another project (active or
/// archived) already uses it, then `id-2`, `id-3`, ...
pub fn unique_session_prefix(id: &str, existing: &[&ProjectRecord]) -> String {
    let taken: HashSet<String> = existing
        .iter()
        .filter(|row| row.id != id)
        .map(|row| resolve_session_prefix(row))
        .collect();
    let derived = session_prefix(id);
    if !taken.contains(&derived) {
        return derived;
    }
    if !taken.contains(id) {
        return id.into();
    }
    (2..)
        .map(|i| format!("{id}-{i}"))
        .find(|c| !taken.contains(c))
        .expect("an unused prefix exists")
}

// ── HTTP handlers ───────────────────────────────────────────────────────────

pub async fn list_handler(
    State(projects): State<Arc<Projects>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let list = projects.list().await?;
    Ok(Json(json!({ "projects": list })))
}

pub async fn add_handler(
    State(projects): State<Arc<Projects>>,
    body: Bytes,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    let input: AddProjectInput =
        serde_json::from_slice(&body).map_err(|e| ApiError::invalid_json(&e))?;
    let project = projects.add(input).await?;
    Ok((StatusCode::CREATED, Json(json!({ "project": project }))))
}

pub async fn get_handler(
    State(projects): State<Arc<Projects>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let project = projects.get(&id).await?;
    Ok(Json(json!({ "status": "ok", "project": project })))
}

pub async fn remove_handler(
    State(projects): State<Arc<Projects>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    projects.remove(&id).await?;
    Ok(Json(json!({ "projectId": id, "removedStorageDir": false })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ids_match_the_go_rules() {
        let cases = [
            ("my-repo", "my-repo"),
            ("My Repo", "my-repo"),
            ("café", "cafe"),
            ("app (v2)", "app-v2"),
            ("..hidden", "hidden"),
            ("a..b", "a.b"),
            ("__init", "init"),
            ("trailing---", "trailing"),
            ("日本語", "project"),
            ("Ünïcödé Prøject", "unicode-pr-ject"),
        ];
        for (folder, want) in cases {
            let path = Path::new("/base").join(folder);
            assert_eq!(default_project_id(&path), want, "folder {folder:?}");
        }
        assert_eq!(default_project_id(Path::new("/")), "project");
    }

    #[test]
    fn id_validation() {
        for ok in ["a", "repo", "Repo.v2", "a_b-c", "1"] {
            assert!(validate_project_id(ok).is_ok(), "{ok}");
        }
        for bad in ["", ".", ".a", "-a", "a..b", "a/b", "a\\b", "a b", "é"] {
            let err = validate_project_id(bad).unwrap_err();
            assert_eq!(err.code, "INVALID_PROJECT_ID", "{bad}");
        }
    }

    #[test]
    fn session_prefixes() {
        assert_eq!(session_prefix("short"), "short");
        assert_eq!(session_prefix("orch-setup-test2"), "orch-setup-t");
        assert_eq!(session_prefix(""), "orc");

        let rec = |id: &str, prefix: &str| ProjectRecord {
            id: id.into(),
            path: format!("/{id}"),
            display_name: id.into(),
            kind: KIND_SINGLE_REPO.into(),
            repo_origin_url: String::new(),
            session_prefix: prefix.into(),
            registered_at: Utc::now(),
            archived_at: None,
        };
        let first = rec("orch-setup-test", "");
        assert_eq!(
            unique_session_prefix("orch-setup-test2", &[&first]),
            "orch-setup-test2"
        );
        let taken_full = rec("other", "orch-setup-test2");
        assert_eq!(
            unique_session_prefix("orch-setup-test2", &[&first, &taken_full]),
            "orch-setup-test2-2"
        );
        assert_eq!(unique_session_prefix("fresh", &[&first]), "fresh");
        // A project's own row never blocks its prefix.
        let same = rec("fresh", "");
        assert_eq!(unique_session_prefix("fresh", &[&same]), "fresh");
    }

    #[test]
    fn path_normalization() {
        let home = std::env::temp_dir().join("home");
        assert_eq!(
            normalize_path("  ", None).unwrap_err().code,
            "PATH_REQUIRED"
        );
        assert_eq!(
            normalize_path("~", Some(home.clone())).unwrap(),
            clean(&home)
        );
        assert_eq!(
            normalize_path("~/code/x", Some(home.clone())).unwrap(),
            clean(&home.join("code").join("x"))
        );
        let base = std::env::temp_dir();
        let messy = format!("{}/a/./b/../c", base.display());
        assert_eq!(
            normalize_path(&messy, None).unwrap(),
            clean(&base.join("a").join("c"))
        );
        assert!(normalize_path("relative/dir", None).unwrap().is_absolute());
        assert_eq!(normalize_path("~", None).unwrap_err().code, "INVALID_PATH");
    }
}
