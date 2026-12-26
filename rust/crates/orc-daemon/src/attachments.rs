//! Files attached to messages.
//!
//! A file is uploaded on its own (`POST /api/v1/attachments?name=`, the raw
//! bytes) and waits under `<data>/attachments/staged/<file id>/<name>` until
//! a message names its id. It then moves to
//! `<data>/attachments/<session id>/<file id>/<name>`, and the agent is told
//! the path: any type of file goes, and the agent reads what it needs of it.
//! The daemon can be on another computer than the app, so files are always
//! uploaded rather than named by a path of the app's.
//!
//! Beside a file agents cannot read as it is (Office documents, zips), its
//! text is kept in `<file id>/as-text/<name>.txt` (see [`crate::file_text`]).
//!
//! A chat's files go when it ends; an upload no message used goes after a day.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::Context as _;
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use orc_acp::{Prompt, PromptImage};
use orc_store::conversation::{self, NewFile};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::chat::new_id;
use crate::envelope::ApiError;
use crate::file_text;
use crate::sessions::{MAX_ATTACHMENTS, Sessions, add_user_turn};

/// The largest file, and the most one message's files may add up to.
pub const MAX_FILE_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_MESSAGE_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// The longest file name kept (characters); a longer one loses its middle part.
const MAX_NAME_CHARS: usize = 100;
/// The same in bytes: Linux takes 255, less `.txt` for its text's name.
const MAX_NAME_BYTES: usize = 240;
/// How long an upload waits for its message.
const STAGED_FOR: Duration = Duration::from_secs(24 * 60 * 60);
const STAGED: &str = "staged";
const AS_TEXT: &str = "as-text";
const ID_PREFIX: &str = "file";

/// An uploaded file no message carries yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedFile {
    pub id: String,
    pub name: String,
    pub size: u64,
}

/// What a user's message carries, before it is stored.
#[derive(Debug, Clone, Default)]
pub struct Outgoing {
    pub text: String,
    pub images: Vec<PromptImage>,
    pub files: Vec<StagedFile>,
    /// Who wrote it (a message's `origin`).
    pub origin: &'static str,
    /// A note for the agent, not stored with the message (see [`crate::sent`]).
    pub context: Option<String>,
}

/// The attachments folder (`<data>/attachments`).
#[derive(Debug, Clone)]
pub struct Attachments {
    root: PathBuf,
}

impl Attachments {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Where a chat's files are.
    pub fn session_dir(&self, session: &str) -> PathBuf {
        self.root.join(session)
    }

    fn staged_dir(&self, id: &str) -> PathBuf {
        self.root.join(STAGED).join(id)
    }

    /// Stores an uploaded file until a message names it.
    fn stage(&self, name: &str, data: &[u8]) -> std::io::Result<StagedFile> {
        self.sweep_staged();
        let id = new_id(ID_PREFIX);
        let name = clean_name(name);
        let dir = self.staged_dir(&id);
        std::fs::create_dir_all(&dir)?;
        let written = std::fs::write(dir.join(&name), data);
        if let Err(err) = written {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(err);
        }
        if let Some(text) = file_text::extract(&name, data) {
            // Only a help: without it the agent still has the file.
            let as_text = dir.join(AS_TEXT);
            let kept = std::fs::create_dir_all(&as_text)
                .and_then(|()| std::fs::write(as_text.join(format!("{name}.txt")), text));
            if let Err(err) = kept {
                tracing::warn!(error = %err, "could not keep an attached file's text");
            }
        }
        Ok(StagedFile {
            id,
            name,
            size: data.len() as u64,
        })
    }

    /// The uploads a message names, checked: known, distinct, and within the limits
    /// together with its `images`.
    pub fn staged(&self, ids: &[String], images: usize) -> Result<Vec<StagedFile>, ApiError> {
        if ids.len() + images > MAX_ATTACHMENTS {
            return Err(ApiError::bad_request(
                "TOO_MANY_ATTACHMENTS",
                format!("A message can carry at most {MAX_ATTACHMENTS} files and images."),
            ));
        }
        let mut files: Vec<StagedFile> = Vec::new();
        for id in ids {
            let file = Some(id)
                .filter(|id| is_file_id(id) && !files.iter().any(|f| f.id == **id))
                .and_then(|id| self.find_staged(id))
                .ok_or_else(|| {
                    ApiError::bad_request(
                        "ATTACHMENT_NOT_FOUND",
                        "An attached file is no longer there. Attach it again.",
                    )
                })?;
            files.push(file);
        }
        if files.iter().map(|f| f.size).sum::<u64>() > MAX_MESSAGE_FILE_BYTES {
            return Err(ApiError::bad_request(
                "ATTACHMENT_TOO_LARGE",
                "A message's files can be at most 100 MB together.",
            ));
        }
        Ok(files)
    }

    fn find_staged(&self, id: &str) -> Option<StagedFile> {
        std::fs::read_dir(self.staged_dir(id))
            .ok()?
            .flatten()
            .find_map(|entry| {
                let meta = entry.metadata().ok().filter(|m| m.is_file())?;
                Some(StagedFile {
                    id: id.to_string(),
                    name: entry.file_name().to_string_lossy().into_owned(),
                    size: meta.len(),
                })
            })
    }

    /// A message's delivery to a chat.
    pub fn delivery(&self) -> Delivery {
        Delivery {
            attachments: self.clone(),
            moved: Arc::default(),
        }
    }

    /// Removes an ended chat's files.
    pub fn remove_session(&self, session: &str) {
        // An id is a folder's name; never the root or the uploads.
        if session.is_empty() || session == STAGED {
            return;
        }
        match std::fs::remove_dir_all(self.session_dir(session)) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                tracing::warn!(session, error = %err, "could not remove the chat's attached files");
            }
            _ => {}
        }
    }

    /// Removes uploads no message used.
    pub fn sweep_staged(&self) {
        let Ok(entries) = std::fs::read_dir(self.root.join(STAGED)) else {
            return;
        };
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|at| SystemTime::now().duration_since(at).ok())
                .is_some_and(|age| age > STAGED_FOR);
            if old {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// One message's delivery. Its files move while the message is being written
/// to the store; when that write fails, [`Self::undo`] makes them uploads
/// again, so the message can be sent again.
#[derive(Clone)]
pub struct Delivery {
    attachments: Attachments,
    /// Where each moved folder was, and is.
    moved: Arc<Mutex<Vec<(PathBuf, PathBuf)>>>,
}

impl Delivery {
    /// Moves the files back. For a write that failed.
    pub fn undo(&self) {
        for (from, to) in self.moved.lock().expect("moved lock").drain(..) {
            if let Err(err) = std::fs::rename(&to, &from) {
                tracing::warn!(error = %err, "could not take back an attached file");
            }
        }
    }

    /// Records a queued turn with the user's message, moves its files into
    /// the chat's folder, and returns the prompt for the agent. Runs inside
    /// the store's write, so a message never names a file that is not there.
    pub fn deliver(
        &self,
        c: &rusqlite::Connection,
        session: &str,
        turn: &str,
        client_message_id: &str,
        message: Outgoing,
    ) -> anyhow::Result<Prompt> {
        let Outgoing {
            text,
            images,
            files,
            origin,
            context,
        } = message;
        let dir = self.attachments.session_dir(session);
        if !files.is_empty() {
            std::fs::create_dir_all(&dir).context("create the chat's attachments folder")?;
        }
        for file in &files {
            let (from, to) = (self.attachments.staged_dir(&file.id), dir.join(&file.id));
            std::fs::rename(&from, &to)
                .with_context(|| format!("move the attached file {}", file.id))?;
            self.moved.lock().expect("moved lock").push((from, to));
        }
        let id = add_user_turn(c, origin, session, turn, &text, client_message_id, &images)?;
        let rows: Vec<NewFile> = files
            .iter()
            .map(|f| NewFile {
                id: &f.id,
                name: &f.name,
                size: f.size as i64,
            })
            .collect();
        conversation::insert_files(c, session, &id, &rows)?;
        Ok(Prompt {
            text: with_files(text, &dir, &files),
            images,
            context,
        })
    }
}

/// `file-<32 hex digits>`: nothing that could name another folder.
fn is_file_id(id: &str) -> bool {
    id.strip_prefix(ID_PREFIX)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The message's text, then where its files are, for the agent.
fn with_files(text: String, dir: &Path, files: &[StagedFile]) -> String {
    if files.is_empty() {
        return text;
    }
    let mut out = text;
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str("Attached files:");
    for file in files {
        let folder = dir.join(&file.id);
        let path = folder.join(&file.name);
        out.push_str(&format!("\n- {} ({} bytes)", path.display(), file.size));
        let as_text = folder.join(AS_TEXT).join(format!("{}.txt", file.name));
        if as_text.is_file() {
            out.push_str(&format!(", its text: {}", as_text.display()));
        }
    }
    out
}

/// A name safe to give a file on any system: the last part of a path, without
/// characters or endings Windows refuses, control characters, or its reserved names.
fn clean_name(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let name: String = last
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let name = name.trim().trim_end_matches(['.', ' ']);
    if name.is_empty() {
        return "file".into();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 && name[dot..].chars().count() <= 20 => name.split_at(dot),
        _ => (name, ""),
    };
    let room = MAX_NAME_CHARS - ext.chars().count();
    let mut stem: String = stem.chars().take(room).collect();
    while stem.len() + ext.len() > MAX_NAME_BYTES {
        stem.pop();
    }
    // `con.txt` is the console too: only what is before the first dot counts.
    let base = stem.split('.').next().unwrap_or("").trim_end();
    let upper = base.to_ascii_uppercase();
    let reserved = matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        upper.strip_prefix(p).is_some_and(|n| {
            n.chars().count() == 1 && n.chars().all(|c| "0123456789¹²³".contains(c))
        })
    });
    format!("{}{stem}{ext}", if reserved { "_" } else { "" })
}

#[derive(Debug, Deserialize)]
pub struct UploadQuery {
    #[serde(default)]
    name: String,
}

/// `POST /api/v1/attachments?name=` (Rust-only): the file's bytes as the body
/// → 201 `{file: {id, name, size}}`.
pub async fn upload_handler(
    State(s): State<Arc<Sessions>>,
    Query(q): Query<UploadQuery>,
    body: Result<Bytes, BytesRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let body = body.map_err(|err| {
        if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
            ApiError::bad_request("ATTACHMENT_TOO_LARGE", "A file can be at most 50 MB.")
        } else {
            ApiError::bad_request("INVALID_ATTACHMENT_DATA", "The file did not arrive whole.")
        }
    })?;
    if body.is_empty() {
        return Err(ApiError::bad_request(
            "INVALID_ATTACHMENT_DATA",
            "The file is empty.",
        ));
    }
    let attachments = s.attachments().clone();
    let stored = tokio::task::spawn_blocking(move || attachments.stage(&q.name, &body))
        .await
        .map_err(anyhow::Error::from)
        .and_then(|r| r.map_err(anyhow::Error::from));
    let file = stored.map_err(|e| {
        ApiError::internal_cause("ATTACHMENT_STORE_FAILED", "Could not store the file", &e)
    })?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "file": { "id": file.id, "name": file.name, "size": file.size } })),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_on_any_system() {
        for (raw, clean) in [
            ("report.pdf", "report.pdf"),
            ("../../etc/passwd", "passwd"),
            ("C:\\Users\\me\\a b.txt", "a b.txt"),
            ("a<b>:c?.txt", "a_b__c_.txt"),
            ("line\nbreak.txt", "line_break.txt"),
            ("trailing. . ", "trailing"),
            ("..", "file"),
            ("", "file"),
            (".env", ".env"),
            ("CON", "_CON"),
            ("nul.tar.gz", "_nul.tar.gz"),
            ("com1.txt", "_com1.txt"),
            ("common.txt", "common.txt"),
            ("räksmörgås.docx", "räksmörgås.docx"),
        ] {
            assert_eq!(clean_name(raw), clean, "{raw:?}");
        }
        let long = clean_name(&format!("{}.tar", "ö".repeat(300)));
        assert_eq!(long.chars().count(), MAX_NAME_CHARS);
        assert!(long.ends_with(".tar"));
        let wide = clean_name(&format!("{}.pdf", "\u{8a9e}".repeat(90)));
        assert!(
            wide.len() <= MAX_NAME_BYTES && wide.ends_with("\u{8a9e}.pdf"),
            "{wide}"
        );
    }

    #[test]
    fn only_known_uploads_are_found() {
        let tmp = tempfile::tempdir().unwrap();
        let a = Attachments::new(tmp.path().join("attachments"));
        let file = a.stage("notes.txt", b"hi").unwrap();
        assert_eq!(
            a.staged(std::slice::from_ref(&file.id), 0).unwrap(),
            std::slice::from_ref(&file)
        );
        for bad in [
            vec!["file-../../x".to_string()],
            vec!["..".to_string()],
            vec![new_id(ID_PREFIX)],
            vec![file.id.clone(), file.id.clone()],
        ] {
            assert!(a.staged(&bad, 0).is_err(), "{bad:?}");
        }
        assert!(
            a.staged(std::slice::from_ref(&file.id), MAX_ATTACHMENTS)
                .is_err()
        );
        // A message that could not be stored gives its files back.
        let store = orc_store::Store::open_in_memory().unwrap();
        let delivery = a.delivery();
        let (writing, sent) = (delivery.clone(), file.clone());
        let failed = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(store.write(move |c| {
                let message = Outgoing {
                    files: vec![sent],
                    ..Default::default()
                };
                // No such session: the insert is refused after the move.
                writing.deliver(c, "p-1", "t", "", message)?;
                Ok(((), vec![]))
            }));
        assert!(failed.is_err());
        assert!(a.staged(std::slice::from_ref(&file.id), 0).is_err());
        delivery.undo();
        assert_eq!(
            a.staged(std::slice::from_ref(&file.id), 0).unwrap(),
            std::slice::from_ref(&file)
        );
        a.sweep_staged();
        assert!(
            a.staged(std::slice::from_ref(&file.id), 0).is_ok(),
            "a new upload is kept"
        );
    }
}
