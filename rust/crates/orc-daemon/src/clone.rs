//! Cloning a repository as a project, so a daemon on another machine can be
//! given projects without anyone logging in to it.
//!
//! Ported from the Go daemon (`backend/internal/service/project/clone.go`),
//! with its routes, JSON shapes and error codes:
//!
//! - `POST /projects/clone/check`: where the clone would go, without touching
//!   the network.
//! - `POST /projects/clone/prepare` and `.../prepare/stream`: clone without
//!   registering; the stream reports git's progress as server-sent events,
//!   `data: {"progress":…}` frames then one `{"result":…}` or `{"error":…}`.
//!   Register the checkout with `POST /projects` and its `clonePreparationId`,
//!   or drop it with `POST /projects/clone/cleanup`.
//! - `POST /projects/clone`: clone and register in one call.
//!
//! The checkout is made in a hidden staging folder beside the destination
//! and renamed into place only once git succeeds, so a failed or cancelled
//! clone never leaves a half-filled destination. A clone is cancelled when
//! its request goes away (the client disconnects): git's whole process tree
//! is ended and the staging folder removed.
//!
//! Unlike the Go daemon, `destinationParent` may be left out: the clone then
//! goes to `<ORC_HOME>/repos`, so a server keeps its clones beside its state.

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use process_wrap::tokio::{CommandWrap, KillOnDrop};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, oneshot};
use tokio_stream::wrappers::ReceiverStream;

use crate::envelope::ApiError;
use crate::projects::{self, AddProjectInput, Project, Projects};
use crate::router::Stopping;

/// Inside a prepared checkout's `.git`: the preparation id that owns it,
/// until the checkout is registered or released.
pub const MARKER: &str = ".orc-clone-prepared";
/// Staging folders: `<parent>/.orc-clone-<uuid>`.
const STAGING_PREFIX: &str = ".orc-clone-";
/// Attempts for a clone that fails on the network.
const MAX_ATTEMPTS: u32 = 3;
/// Git's stderr kept for classifying a failure.
const MAX_STDERR: usize = 32 * 1024;
/// Longest line kept from git's stderr.
const MAX_STDERR_LINE: usize = 4 * 1024;
/// Allowed URL schemes (besides scp-style `user@host:path`).
const SCHEMES: &[&str] = &["file", "git", "http", "https", "ssh"];

// ── Wire types ──────────────────────────────────────────────────────────────

/// `CloneProjectInput` in the Go OpenAPI spec.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneInput {
    #[serde(default)]
    pub remote_url: String,
    /// Required by the Go daemon; here `<ORC_HOME>/repos` when missing.
    #[serde(default)]
    pub destination_parent: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub config: Option<Value>,
}

/// `CloneDestination` in the Go OpenAPI spec.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloneDestination {
    pub remote_url: String,
    pub path: String,
    pub exists: bool,
    pub can_use_existing: bool,
}

/// `ClonePreparationResult` in the Go OpenAPI spec.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClonePreparation {
    pub path: String,
    pub remote_url: String,
    pub preparation_id: String,
}

/// `CloneProgress` in the Go OpenAPI spec.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CloneProgress {
    pub phase: &'static str,
    pub attempt: u32,
    pub percent: Option<u8>,
}

/// `ProjectClonePreparationCleanupInput` in the Go OpenAPI spec.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupInput {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub preparation_id: String,
    #[serde(default)]
    pub keep_checkout: bool,
}

// ── URLs ────────────────────────────────────────────────────────────────────

/// Rewrites only public GitHub repository roots (`https://github.com/o/r` →
/// `https://github.com/o/r.git`); every other URL keeps its meaning.
pub fn normalize_url(raw: &str) -> String {
    let value = raw.trim();
    let Ok(mut url) = url::Url::parse(value) else {
        return value.to_string();
    };
    let has_user = !url.username().is_empty() || url.password().is_some();
    if has_user
        || url.host_str() != Some("github.com")
        || !matches!(url.scheme(), "https" | "http")
        || url.query().is_some()
    {
        return value.to_string();
    }
    let parts: Vec<&str> = url.path().trim_matches('/').split('/').collect();
    if parts.len() != 2 || parts.iter().any(|p| p.is_empty()) {
        return value.to_string();
    }
    let repo = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
    let path = format!("/{}/{repo}.git", parts[0]);
    url.set_path(&path);
    url.set_fragment(None);
    url.to_string()
}

/// `user@host:path`, git's scp-like syntax: the path, if `raw` is one.
fn scp_path(raw: &str) -> Option<&str> {
    let (before, path) = raw.split_once(':')?;
    let (user, host) = before.split_once('@')?;
    let bad = |s: &str, extra: &[char]| {
        s.is_empty()
            || s.chars()
                .any(|c| c.is_whitespace() || c == '/' || extra.contains(&c))
    };
    if bad(user, &['@']) || bad(host, &[]) || path.is_empty() || path.starts_with("//") {
        return None;
    }
    Some(path)
}

/// The folder name a clone of `raw` gets: the URL's last path segment
/// without `.git`. Refuses URLs that carry credentials.
pub fn repository_name(raw: &str) -> Result<String, ApiError> {
    if raw.is_empty()
        || raw.chars().any(|c| matches!(c, '\r' | '\n' | '\t' | ' '))
        || raw.starts_with('-')
    {
        return Err(invalid_url());
    }
    let remote_path = match scp_path(raw) {
        Some(path) => path.to_string(),
        None => {
            let url = url::Url::parse(raw).map_err(|_| invalid_url())?;
            let scheme = url.scheme().to_ascii_lowercase();
            if !SCHEMES.contains(&scheme.as_str()) {
                return Err(invalid_url());
            }
            let has_user = !url.username().is_empty();
            let has_password = url.password().is_some();
            let web = scheme == "http" || scheme == "https";
            if has_password || (web && (has_user || url.query().is_some())) {
                return Err(ApiError::bad_request(
                    "GIT_URL_CONTAINS_CREDENTIALS",
                    "Use the server's Git credentials (an SSH key or a credential helper) instead \
                     of putting credentials in the repository URL.",
                ));
            }
            url.path().to_string()
        }
    };
    let trimmed = remote_path.trim_end_matches(['/', '\\']);
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or("");
    let name = base.strip_suffix(".git").unwrap_or(base);
    if name.is_empty()
        || name == "."
        || name == ".."
        || name
            .chars()
            .any(|c| matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return Err(invalid_url());
    }
    Ok(name.to_string())
}

fn invalid_url() -> ApiError {
    ApiError::bad_request(
        "INVALID_GIT_URL",
        "Enter a valid HTTPS, SSH, Git, or file repository URL.",
    )
}

// ── Destinations ────────────────────────────────────────────────────────────

/// Where clones go when the request names no parent folder.
pub fn default_parent(orc_home: &Path) -> PathBuf {
    orc_home.join("repos")
}

/// Refuses a destination too broad to clone into or remove on failure: a
/// filesystem root, the home folder or its Desktop, Documents or Downloads,
/// and orc's own state (except its clone folder).
fn check_destination_safety(
    target: &Path,
    home: Option<&Path>,
    orc_home: &Path,
) -> Result<(), ApiError> {
    let unsafe_path = |reason: &str| {
        ApiError::bad_request(
            "PROJECT_SETUP_PATH_UNSAFE",
            "Selected folder is too broad for automatic Git setup.",
        )
        .with_details(json!({ "path": target.to_string_lossy(), "reason": reason }))
    };
    if target.parent().is_none() {
        return Err(unsafe_path("filesystem root"));
    }
    if let Some(home) = home {
        if same_path(target, home) {
            return Err(unsafe_path("home directory"));
        }
        for broad in ["Desktop", "Documents", "Downloads"] {
            if same_path(target, &home.join(broad)) {
                return Err(unsafe_path(&format!(
                    "{} directory",
                    broad.to_ascii_lowercase()
                )));
            }
        }
    }
    let clones = default_parent(orc_home);
    if (same_path(target, orc_home) || target.starts_with(orc_home))
        && !(target.starts_with(&clones) && !same_path(target, &clones))
    {
        return Err(unsafe_path("orc state directory"));
    }
    Ok(())
}

/// The same path; on Windows also across case and `/` vs `\`.
fn same_path(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
        a == b || norm(a).trim_end_matches('\\') == norm(b).trim_end_matches('\\')
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// The normalised URL, the parent folder and the destination of a clone.
fn resolve(
    projects: &Projects,
    input: &CloneInput,
) -> Result<(String, PathBuf, PathBuf), ApiError> {
    let remote_url = normalize_url(&input.remote_url);
    let name = repository_name(&remote_url)?;
    let parent = match input.destination_parent.as_deref().map(str::trim) {
        Some(p) if !p.is_empty() => projects::normalize_path(p, std::env::home_dir())?,
        // Normalised like a given parent, so the path is spelled one way.
        _ => projects::normalize_path(&default_parent(&projects.orc_home).to_string_lossy(), None)?,
    };
    let target = parent.join(name);
    check_destination_safety(&target, std::env::home_dir().as_deref(), &projects.orc_home)?;
    Ok((remote_url, parent, target))
}

fn check_input(input: &CloneInput) -> Result<(), ApiError> {
    if input.config.is_some() {
        return Err(ApiError::bad_request(
            "NOT_SUPPORTED",
            "Project configuration is not supported yet.",
        ));
    }
    if let Some(id) = &input.project_id {
        projects::validate_project_id(id.trim())?;
    }
    Ok(())
}

// ── Preparation markers ─────────────────────────────────────────────────────

fn marker_path(checkout: &Path) -> PathBuf {
    checkout.join(".git").join(MARKER)
}

/// The preparation id that owns `checkout`, if it carries a valid marker.
pub fn read_marker(checkout: &Path) -> std::io::Result<Option<String>> {
    let path = marker_path(checkout);
    match std::fs::symlink_metadata(&path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
        Ok(meta) if !meta.is_file() => {
            return Err(std::io::Error::other(
                "the clone marker is not a regular file",
            ));
        }
        Ok(_) => {}
    }
    let id = std::fs::read_to_string(&path)?.trim().to_string();
    if id.len() != 64 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(std::io::Error::other("the clone marker is invalid"));
    }
    Ok(Some(id))
}

pub fn remove_marker(checkout: &Path) {
    let _ = std::fs::remove_file(marker_path(checkout));
}

/// Compares without an early exit, like the API token.
pub fn same_preparation_id(actual: &str, requested: &str) -> bool {
    let (a, b) = (actual.as_bytes(), requested.trim().as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ── Git progress ────────────────────────────────────────────────────────────

/// Git's progress titles (with `LC_ALL=C`) and the phases they report.
const PHASES: &[(&str, &str)] = &[
    ("Enumerating objects", "enumerating_objects"),
    ("Counting objects", "counting_objects"),
    ("Compressing objects", "compressing_objects"),
    ("Receiving objects", "receiving_objects"),
    ("Resolving deltas", "resolving_deltas"),
    ("Updating files", "updating_files"),
    ("Checking out files", "updating_files"),
    ("Filtering content", "filtering_content"),
];
const PHASE_RETRYING: &str = "retrying";

/// A progress line's phase and, when git prints one, its percent, as in
/// `Receiving objects:  45% (1234/2700), 12.30 MiB | …`.
pub fn progress_line(line: &str) -> Option<(&'static str, Option<u8>)> {
    let line = line.strip_prefix("remote: ").unwrap_or(line);
    let (title, rest) = line.split_once(':')?;
    let phase = PHASES.iter().find(|(t, _)| *t == title)?.1;
    let percent = rest
        .split_once('%')
        .and_then(|(value, _)| value.trim().parse::<u8>().ok())
        .filter(|p| *p <= 100);
    Some((phase, percent))
}

/// Splits git's stderr into lines (progress redraws end in `\r`). Progress
/// lines become reports; the rest is kept, bounded, to classify a failure.
/// Git may print a URL with secrets in it, so the kept text is never
/// returned to a client or logged.
#[derive(Default)]
struct StderrLines {
    kept: String,
    pending: Vec<u8>,
    last: Option<(&'static str, Option<u8>)>,
}

impl StderrLines {
    fn push(&mut self, chunk: &[u8], mut report: impl FnMut(&'static str, Option<u8>)) {
        for &byte in chunk {
            if byte == b'\r' || byte == b'\n' {
                let line = String::from_utf8_lossy(&self.pending).into_owned();
                self.pending.clear();
                self.line(&line, &mut report);
            } else if self.pending.len() < MAX_STDERR_LINE {
                self.pending.push(byte);
            }
        }
    }

    fn line(&mut self, line: &str, report: &mut impl FnMut(&'static str, Option<u8>)) {
        if line.is_empty() {
            return;
        }
        if let Some(progress) = progress_line(line) {
            if self.last != Some(progress) {
                self.last = Some(progress);
                report(progress.0, progress.1);
            }
            return;
        }
        if self.kept.len() < MAX_STDERR {
            self.kept.push_str(line);
            self.kept.push('\n');
        }
    }

    fn text(&self) -> String {
        format!("{}{}", self.kept, String::from_utf8_lossy(&self.pending))
    }
}

/// Whether a clone failed on the network (worth retrying) rather than on
/// credentials or a missing repository.
fn transient_failure(output: &str) -> bool {
    let output = output.to_lowercase();
    const PERMANENT: &[&str] = &[
        "authentication failed",
        "permission denied",
        "repository not found",
        "could not read username",
        "host key verification failed",
        "access denied",
    ];
    const TRANSIENT: &[&str] = &[
        "could not resolve host",
        "could not resolve hostname",
        "failed to connect",
        "connection timed out",
        "connection reset",
        "connection refused",
        "remote end hung up",
        "early eof",
        "http 502",
        "http 503",
        "http 504",
        "returned error: 502",
        "returned error: 503",
        "returned error: 504",
        "operation timed out",
        "tls connection was non-properly terminated",
    ];
    !PERMANENT.iter().any(|p| output.contains(p)) && TRANSIENT.iter().any(|t| output.contains(t))
}

// ── Cloning ─────────────────────────────────────────────────────────────────

/// Why a clone attempt ended without a checkout.
enum Attempt {
    Done,
    Failed(String),
    Cancelled,
}

fn clone_cancelled() -> ApiError {
    ApiError::bad_request("GIT_CLONE_CANCELLED", "Repository cloning was cancelled.")
}

fn destination_unavailable(message: &str) -> ApiError {
    ApiError::bad_request("CLONE_DESTINATION_UNAVAILABLE", message.to_string())
}

/// One `git clone` into `staging`, ended early if `cancel` fires.
async fn run_git_clone(
    remote_url: &str,
    staging: &Path,
    attempt: u32,
    progress: Option<&mpsc::Sender<CloneProgress>>,
    cancel: &mut oneshot::Receiver<()>,
) -> Result<Attempt, ApiError> {
    let mut cmd = CommandWrap::with_new("git", |cmd| {
        cmd.args(["clone", "--origin", "origin", "--progress", "--"])
            .arg(remote_url)
            .arg(staging)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            // Never wait on a prompt; read git's messages in English.
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "Never")
            .env("LC_ALL", "C")
            .env_remove(orc_acp::TOKEN_ENV);
    });
    // git starts helpers (remote-https, index-pack); they end with it.
    #[cfg(windows)]
    {
        use process_wrap::tokio::{CreationFlags, JobObject};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.wrap(CreationFlags(CREATE_NO_WINDOW)).wrap(JobObject);
    }
    #[cfg(unix)]
    cmd.wrap(process_wrap::tokio::ProcessGroup::leader());
    cmd.wrap(KillOnDrop);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(ApiError::bad_request(
                "GIT_NOT_FOUND",
                "Git is required to clone a repository.",
            ));
        }
        Err(err) => {
            return Err(ApiError::internal(
                "GIT_CLONE_FAILED",
                format!("Could not start git: {err}"),
            ));
        }
    };

    let mut stderr = child.stderr().take().expect("piped stderr");
    let progress = progress.cloned();
    let reader = tokio::spawn(async move {
        let mut lines = StderrLines::default();
        let mut buf = [0u8; 4096];
        loop {
            match stderr.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => lines.push(&buf[..n], |phase, percent| {
                    if let Some(tx) = &progress {
                        // Never hold git up for a slow client.
                        let _ = tx.try_send(CloneProgress {
                            phase,
                            attempt,
                            percent,
                        });
                    }
                }),
            }
        }
        lines.text()
    });

    enum Ended {
        Exited(std::io::Result<std::process::ExitStatus>),
        Cancelled,
    }
    let ended = tokio::select! {
        status = child.wait() => Ended::Exited(status),
        _ = &mut *cancel => Ended::Cancelled,
    };
    match ended {
        Ended::Cancelled => {
            // Ends the whole tree and waits, so the staging folder is free.
            let _ = Box::into_pin(child.kill()).await;
            reader.abort();
            Ok(Attempt::Cancelled)
        }
        Ended::Exited(status) => {
            let output = reader.await.unwrap_or_default();
            match status {
                Ok(status) if status.success() => Ok(Attempt::Done),
                _ => Ok(Attempt::Failed(output)),
            }
        }
    }
}

async fn remove_dir(path: PathBuf) -> std::io::Result<()> {
    tokio::task::spawn_blocking(move || match std::fs::remove_dir_all(&path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    })
    .await
    .unwrap_or_else(|err| Err(std::io::Error::other(err)))
}

/// Clones into a staging folder and renames it into place. Runs until it
/// finishes or `cancel` fires (its sender is dropped); either way nothing
/// but a finished checkout is left behind.
async fn prepare_in_task(
    remote_url: String,
    parent: PathBuf,
    target: PathBuf,
    progress: Option<mpsc::Sender<CloneProgress>>,
    mut cancel: oneshot::Receiver<()>,
) -> Result<ClonePreparation, ApiError> {
    match std::fs::symlink_metadata(&target) {
        Ok(_) => {
            return Err(ApiError::conflict(
                "CLONE_DESTINATION_EXISTS",
                "A folder with this repository name already exists in the selected destination.",
            )
            .with_details(json!({ "path": target.to_string_lossy() })));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(destination_unavailable(
                "The clone destination could not be inspected.",
            ));
        }
    }
    std::fs::create_dir_all(&parent)
        .map_err(|_| destination_unavailable("orc could not create the destination folder."))?;
    let staging = parent.join(format!("{STAGING_PREFIX}{}", uuid::Uuid::new_v4().simple()));

    let result = clone_attempts(&remote_url, &staging, progress.as_ref(), &mut cancel).await;
    let result = match result {
        Ok(()) => finish(&remote_url, &staging, &target).await,
        Err(err) => Err(err),
    };
    if result.is_err()
        && let Err(err) = remove_dir(staging.clone()).await
    {
        tracing::warn!(path = %staging.display(), error = %err, "could not remove a clone's staging folder");
    }
    result
}

async fn clone_attempts(
    remote_url: &str,
    staging: &Path,
    progress: Option<&mpsc::Sender<CloneProgress>>,
    cancel: &mut oneshot::Receiver<()>,
) -> Result<(), ApiError> {
    for attempt in 1..=MAX_ATTEMPTS {
        match run_git_clone(remote_url, staging, attempt, progress, cancel).await? {
            Attempt::Done => return Ok(()),
            Attempt::Cancelled => return Err(clone_cancelled()),
            Attempt::Failed(output) if transient_failure(&output) => {
                if attempt == MAX_ATTEMPTS {
                    return Err(ApiError::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "unavailable",
                        "GIT_CLONE_NETWORK_FAILED",
                        "The connection failed after three attempts. Check the server's \
                         connection, then retry.",
                    ));
                }
                remove_dir(staging.to_path_buf()).await.map_err(|_| {
                    destination_unavailable(
                        "orc could not reset the temporary clone. Choose another destination.",
                    )
                })?;
                if let Some(tx) = progress {
                    let _ = tx.try_send(CloneProgress {
                        phase: PHASE_RETRYING,
                        attempt: attempt + 1,
                        percent: None,
                    });
                }
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs(u64::from(attempt))) => {}
                    _ = &mut *cancel => return Err(clone_cancelled()),
                }
            }
            Attempt::Failed(_) => {
                return Err(ApiError::bad_request(
                    "GIT_CLONE_FAILED",
                    "Could not clone this repository. Check the URL, the server's Git \
                     credentials, and its network connection.",
                ));
            }
        }
    }
    unreachable!("the last attempt returns")
}

/// Marks the finished checkout as this preparation's and moves it into place.
async fn finish(
    remote_url: &str,
    staging: &Path,
    target: &Path,
) -> Result<ClonePreparation, ApiError> {
    let preparation_id = crate::auth::generate_token().map_err(|_| {
        ApiError::internal(
            "CLONE_PREPARATION_FAILED",
            "orc could not identify the prepared clone",
        )
    })?;
    std::fs::write(marker_path(staging), format!("{preparation_id}\n")).map_err(|_| {
        ApiError::bad_request(
            "CLONE_PREPARATION_FAILED",
            "orc could not mark the prepared clone for cleanup.",
        )
    })?;
    std::fs::rename(staging, target).map_err(|_| {
        ApiError::conflict(
            "CLONE_DESTINATION_EXISTS",
            "The clone destination became unavailable before the repository could be created.",
        )
        .with_details(json!({ "path": target.to_string_lossy() }))
    })?;
    Ok(ClonePreparation {
        path: target.to_string_lossy().into_owned(),
        remote_url: remote_url.to_string(),
        preparation_id,
    })
}

impl Projects {
    /// `POST /projects/clone/check`.
    pub async fn check_clone(&self, input: CloneInput) -> Result<CloneDestination, ApiError> {
        let (remote_url, _, target) = resolve(self, &input)?;
        let mut out = CloneDestination {
            remote_url: remote_url.clone(),
            path: target.to_string_lossy().into_owned(),
            exists: false,
            can_use_existing: false,
        };
        let meta = match std::fs::symlink_metadata(&target) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(_) => {
                return Err(destination_unavailable(
                    "orc could not inspect this destination. Choose another folder.",
                ));
            }
            Ok(meta) => meta,
        };
        out.exists = true;
        if !meta.is_dir() || !target.join(".git").exists() {
            return Ok(out);
        }
        // Reuse only a repository whose origin is the requested URL; nothing
        // is fetched, reset or removed.
        let origin = crate::git::output(
            &target,
            &["config", "--local", "--get", "remote.origin.url"],
        )
        .await;
        out.can_use_existing = origin.is_some_and(|o| normalize_url(&o) == remote_url);
        Ok(out)
    }

    /// Clones without registering. Dropping the returned future cancels it.
    pub async fn prepare_clone(
        &self,
        input: CloneInput,
        progress: Option<mpsc::Sender<CloneProgress>>,
    ) -> Result<ClonePreparation, ApiError> {
        check_input(&input)?;
        let (remote_url, parent, target) = resolve(self, &input)?;
        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        // The clone runs in its own task, so a cancelled request still ends
        // git and removes the staging folder: dropping `cancel_tx` (with this
        // future) tells the task to stop.
        let task = tokio::spawn(prepare_in_task(
            remote_url, parent, target, progress, cancel_rx,
        ));
        let result = task.await;
        drop(cancel_tx);
        result.unwrap_or_else(|err| {
            Err(ApiError::internal(
                "CLONE_PREPARATION_FAILED",
                format!("The clone stopped unexpectedly: {err}"),
            ))
        })
    }

    /// `POST /projects/clone`: clone, then register through [`Projects::add`].
    pub async fn clone_project(&self, input: CloneInput) -> Result<Project, ApiError> {
        let name = input.name.clone();
        let project_id = input.project_id.clone();
        let prepared = self.prepare_clone(input, None).await?;
        let path = PathBuf::from(&prepared.path);
        if crate::git::output(&path, &["rev-parse", "--verify", "HEAD"])
            .await
            .is_none()
        {
            self.cleanup_after_failure(&prepared).await;
            return Err(ApiError::bad_request(
                "CLONE_EMPTY_REPOSITORY",
                "orc needs a repository with at least one commit.",
            ));
        }
        let added = self
            .add(AddProjectInput {
                path: prepared.path.clone(),
                name,
                project_id,
                clone_preparation_id: prepared.preparation_id.clone(),
                ..AddProjectInput::default()
            })
            .await;
        if added.is_err() {
            self.cleanup_after_failure(&prepared).await;
        }
        added
    }

    async fn cleanup_after_failure(&self, prepared: &ClonePreparation) {
        let input = CleanupInput {
            path: prepared.path.clone(),
            preparation_id: prepared.preparation_id.clone(),
            keep_checkout: false,
        };
        if let Err(err) = self.cleanup_clone(input).await {
            tracing::warn!(path = %prepared.path, error = %err.message, "could not clean up a prepared clone");
        }
    }

    /// `POST /projects/clone/cleanup`: removes an unregistered prepared
    /// checkout, or with `keepCheckout` leaves it and drops orc's claim.
    pub async fn cleanup_clone(&self, input: CleanupInput) -> Result<(), ApiError> {
        if input.preparation_id.trim().is_empty() {
            return Err(ApiError::bad_request(
                "PREPARATION_ID_REQUIRED",
                "preparationId is required",
            ));
        }
        let path = projects::normalize_path(&input.path, std::env::home_dir())?;
        check_destination_safety(&path, std::env::home_dir().as_deref(), &self.orc_home)?;
        let failed = |message: &str| {
            ApiError::bad_request("CLONE_CLEANUP_FAILED", message.to_string())
                .with_details(json!({ "path": path.to_string_lossy() }))
        };
        let _guard = self.add_lock.lock().await;

        let marker = match read_marker(&path) {
            Ok(None) => return Ok(()),
            Ok(Some(id)) => id,
            Err(_) => return Err(failed("The prepared clone could not be inspected.")),
        };
        if !same_preparation_id(&marker, &input.preparation_id) {
            return Err(ApiError::conflict(
                "CLONE_PREPARATION_MISMATCH",
                "This checkout belongs to a different clone preparation.",
            )
            .with_details(json!({ "path": path.to_string_lossy() })));
        }
        if self.is_registered(&path).await? {
            remove_marker(&path);
            return Ok(());
        }
        if input.keep_checkout {
            return std::fs::remove_file(marker_path(&path)).map_err(|_| {
                failed("orc could not release this checkout. Retry before leaving this flow.")
            });
        }
        remove_dir(path.clone())
            .await
            .map_err(|_| failed("The abandoned prepared clone could not be removed."))
    }
}

// ── Handlers ────────────────────────────────────────────────────────────────

fn parse<T: serde::de::DeserializeOwned>(body: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(body).map_err(|e| ApiError::invalid_json(&e))
}

pub async fn check_handler(
    State(projects): State<Arc<Projects>>,
    body: Bytes,
) -> Result<Json<CloneDestination>, ApiError> {
    Ok(Json(projects.check_clone(parse(&body)?).await?))
}

pub async fn prepare_handler(
    State(projects): State<Arc<Projects>>,
    body: Bytes,
) -> Result<Json<ClonePreparation>, ApiError> {
    Ok(Json(projects.prepare_clone(parse(&body)?, None).await?))
}

pub async fn clone_handler(
    State(projects): State<Arc<Projects>>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let project = projects.clone_project(parse(&body)?).await?;
    Ok((StatusCode::CREATED, Json(json!({ "project": project }))))
}

pub async fn cleanup_handler(
    State(projects): State<Arc<Projects>>,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    projects.cleanup_clone(parse(&body)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /projects/clone/prepare/stream`. A bad request is answered as JSON;
/// once the stream starts, failures arrive as its final `{"error":…}` frame.
pub async fn prepare_stream_handler(
    State(projects): State<Arc<Projects>>,
    State(stopping): State<Stopping>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let input: CloneInput = parse(&body)?;
    check_input(&input)?;
    resolve(&projects, &input)?;

    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(64);
    tokio::spawn(async move {
        let (progress_tx, mut progress_rx) = mpsc::channel::<CloneProgress>(64);
        let clone = projects.prepare_clone(input, Some(progress_tx));
        tokio::pin!(clone);
        let frame = |value: Value| Ok(Event::default().data(value.to_string()));
        let stop = stopping.wait();
        tokio::pin!(stop);
        loop {
            tokio::select! {
                biased;
                // The client went away, or the daemon is stopping: dropping
                // the clone future cancels it.
                () = tx.closed() => return,
                () = &mut stop => return,
                result = &mut clone => {
                    while let Ok(progress) = progress_rx.try_recv() {
                        let _ = tx.send(frame(json!({ "progress": progress }))).await;
                    }
                    let last = match result {
                        Ok(result) => json!({ "result": result }),
                        Err(err) => json!({ "error": err }),
                    };
                    let _ = tx.send(frame(last)).await;
                    return;
                }
                Some(progress) = progress_rx.recv() => {
                    if tx.send(frame(json!({ "progress": progress }))).await.is_err() {
                        return;
                    }
                }
            }
        }
    });

    let sse = Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::default());
    Ok(([("x-accel-buffering", "no")], sse).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_roots_gain_dot_git_and_nothing_else_changes() {
        assert_eq!(
            normalize_url(" https://github.com/acme/app "),
            "https://github.com/acme/app.git"
        );
        assert_eq!(
            normalize_url("https://github.com/acme/app.git/"),
            "https://github.com/acme/app.git"
        );
        for kept in [
            "https://github.com/acme/app/tree/main",
            "https://forgejo.example/acme/app",
            "git@github.com:acme/app",
            "ssh://git@forgejo.example:2222/acme/app.git",
        ] {
            assert_eq!(normalize_url(kept), kept);
        }
    }

    #[test]
    fn repository_names_from_every_url_shape() {
        for (url, name) in [
            ("https://github.com/acme/app.git", "app"),
            ("https://forgejo.example/acme/tool/", "tool"),
            ("git@forgejo.example:acme/site.git", "site"),
            ("ssh://git@forgejo.example:2222/acme/api.git", "api"),
            ("git://example.org/lib", "lib"),
            ("file:///srv/git/mono.git", "mono"),
        ] {
            assert_eq!(repository_name(url).unwrap(), name, "{url}");
        }
        for bad in [
            "",
            "-uhttps://x/y",
            "https://x/a b",
            "ftp://example.org/x.git",
            "C:\\repos\\x",
            "https://example.org/",
            "not a url",
        ] {
            assert_eq!(
                repository_name(bad).unwrap_err().code,
                "INVALID_GIT_URL",
                "{bad:?}"
            );
        }
    }

    #[test]
    fn urls_with_credentials_are_refused() {
        for url in [
            "https://user:token@forgejo.example/acme/app.git",
            "https://token@forgejo.example/acme/app.git",
            "https://forgejo.example/acme/app.git?access_token=x",
            "ssh://git:secret@forgejo.example/acme/app.git",
        ] {
            assert_eq!(
                repository_name(url).unwrap_err().code,
                "GIT_URL_CONTAINS_CREDENTIALS",
                "{url}"
            );
        }
        // A user name alone is normal for SSH.
        assert!(repository_name("ssh://git@forgejo.example/acme/app.git").is_ok());
    }

    #[test]
    fn progress_lines_parse() {
        assert_eq!(
            progress_line("Receiving objects:  45% (1234/2700), 12.30 MiB | 3 MiB/s"),
            Some(("receiving_objects", Some(45)))
        );
        assert_eq!(
            progress_line("remote: Counting objects: 100% (10/10), done."),
            Some(("counting_objects", Some(100)))
        );
        assert_eq!(
            progress_line("Checking out files:  12% (1/8)"),
            Some(("updating_files", Some(12)))
        );
        assert_eq!(
            progress_line("remote: Enumerating objects: 42, done."),
            Some(("enumerating_objects", None))
        );
        assert_eq!(progress_line("Cloning into 'x'..."), None);
        assert_eq!(progress_line("fatal: repository not found"), None);
    }

    #[test]
    fn stderr_reports_changes_and_keeps_the_rest() {
        let mut lines = StderrLines::default();
        let mut seen = Vec::new();
        lines.push(
            b"Cloning into 'x'...\nReceiving objects:  10% (1/10)\rReceiving objects:  10% (1/10)\rReceiving objects:  20% (2/10)\rfatal: early EOF\n",
            |phase, percent| seen.push((phase, percent)),
        );
        assert_eq!(
            seen,
            vec![
                ("receiving_objects", Some(10)),
                ("receiving_objects", Some(20))
            ]
        );
        assert_eq!(lines.text(), "Cloning into 'x'...\nfatal: early EOF\n");
        assert!(transient_failure(&lines.text()));
    }

    #[test]
    fn failures_are_classified() {
        assert!(transient_failure(
            "fatal: unable to access: Could not resolve host: x"
        ));
        assert!(!transient_failure(
            "remote: Repository not found.\nfatal: early EOF"
        ));
        assert!(!transient_failure("Permission denied (publickey)."));
        assert!(!transient_failure("fatal: something else"));
    }

    #[test]
    fn broad_destinations_are_refused() {
        let home = PathBuf::from(if cfg!(windows) {
            "C:\\Users\\me"
        } else {
            "/home/me"
        });
        let orc = home.join(".orc");
        let code = |p: &Path| {
            check_destination_safety(p, Some(&home), &orc)
                .err()
                .map(|e| e.code)
        };
        let root = PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" });
        assert_eq!(code(&root), Some("PROJECT_SETUP_PATH_UNSAFE"));
        assert_eq!(code(&home), Some("PROJECT_SETUP_PATH_UNSAFE"));
        assert_eq!(
            code(&home.join("Downloads")),
            Some("PROJECT_SETUP_PATH_UNSAFE")
        );
        assert_eq!(code(&orc), Some("PROJECT_SETUP_PATH_UNSAFE"));
        assert_eq!(code(&orc.join("data")), Some("PROJECT_SETUP_PATH_UNSAFE"));
        assert_eq!(code(&orc.join("repos")), Some("PROJECT_SETUP_PATH_UNSAFE"));
        assert_eq!(code(&orc.join("repos").join("app")), None);
        assert_eq!(code(&home.join("code").join("app")), None);
    }

    #[test]
    fn markers_round_trip_and_compare() {
        let dir = tempfile::tempdir().unwrap();
        let checkout = dir.path();
        assert_eq!(read_marker(checkout).unwrap(), None);
        std::fs::create_dir(checkout.join(".git")).unwrap();
        let id = "ab".repeat(32);
        std::fs::write(marker_path(checkout), format!("{id}\n")).unwrap();
        assert_eq!(read_marker(checkout).unwrap(), Some(id.clone()));
        assert!(same_preparation_id(&id, &format!(" {id} ")));
        assert!(!same_preparation_id(&id, &"cd".repeat(32)));
        std::fs::write(marker_path(checkout), "nope").unwrap();
        assert!(read_marker(checkout).is_err());
        remove_marker(checkout);
        assert_eq!(read_marker(checkout).unwrap(), None);
    }
}
