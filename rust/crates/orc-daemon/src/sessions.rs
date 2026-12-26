//! Chat sessions and their conversations:
//!
//! - `POST /api/v1/sessions`, `GET /api/v1/sessions[?project=]`
//! - `GET/DELETE /api/v1/sessions/{id}`
//! - `GET /api/v1/sessions/{id}/conversation`
//! - `GET /api/v1/sessions/{id}/conversation/file-diff?path=&turnId=` (see
//!   [`crate::file_diff`])
//! - `GET /api/v1/sessions/{id}/workspace/git`, `.../git/file?path=`,
//!   `.../git/commit?sha=` and `.../git/commit/file?sha=&path=` (see
//!   [`crate::workspace_git`])
//! - `POST /api/v1/sessions/{id}/conversation/messages` (text and images)
//! - `GET /api/v1/sessions/{id}/conversation/messages/{messageId}/images/{index}`
//! - `POST /api/v1/sessions/{id}/conversation/interrupt`
//! - `POST /api/v1/sessions/{id}/conversation/approvals/{requestId}/resolve`
//! - `GET /api/v1/sessions/{id}/conversation/models`,
//!   `PATCH /api/v1/sessions/{id}/conversation/settings` (model and
//!   permission mode; see [`crate::settings`])
//! - `GET /api/v1/agents/{agent}/models` (for a chat not started yet)
//!
//! Paths, JSON shapes and error codes follow the Go daemon's OpenAPI spec
//! (`ControllersSessionView`, `ConversationSnapshotResponse`, ...), filled in
//! as far as this port has the facts. Each chat runs Claude Code over ACP in
//! its own git worktree ([`crate::worktree`]); one task per session owns its
//! agent ([`crate::chat`]).

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use orc_acp::{Prompt, PromptImage};
use orc_store::conversation::{self, NewMessage};
use orc_store::sessions::{self, SessionPatch, SessionRecord, activity};
use orc_store::{NewEvent, Store};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;

use crate::agent::{self, AgentSettings, Harness};
use crate::agent_tools::AgentTools;
use crate::attachments::{Attachments, Outgoing, StagedFile};
use crate::chat::{self, Command, driver_unavailable, new_id, updated_event};
use crate::commands;
use crate::envelope::ApiError;
use crate::projects::{self, MAX_DISPLAY_NAME_LEN, Projects};
use crate::sent;
use crate::settings::{self, SettingsInput};
use crate::workspace_git;
use crate::worktree::{Removal, Worktrees};

/// What a chat's `workspace` object reports.
mod workspace {
    pub const KIND_WORKTREE: &str = "worktree";
    pub const KIND_PROJECT: &str = "project";
    /// A plain chat (no project): it runs in an empty folder of its own.
    pub const KIND_CHAT: &str = "chat";
    /// A bot's chat ([`crate::bots`]), in a folder of its own.
    pub const KIND_BOT: &str = "bot";
    /// A bot's background task, in the bot's folder.
    pub const KIND_BOT_TASK: &str = "bot_task";
    pub const PREPARING: &str = "preparing";
    pub const READY: &str = "ready";
    pub const REMOVED: &str = "removed";
    pub const KEPT: &str = "kept";
    pub const NOTE_PREPARING: &str = "Preparing the worktree";
    pub const NOTE_UNCOMMITTED: &str = "uncommitted changes";
    pub const NOTE_BRANCH_KEPT: &str = "The branch was kept";
}

pub struct Sessions {
    store: Store,
    agents: AgentSettings,
    worktrees: Worktrees,
    /// Where plain chats' folders are (`<data>/chats/<id>`).
    chats_root: PathBuf,
    /// Where bots' folders are (`<data>/bots/<id>`).
    bots_root: PathBuf,
    attachments: Attachments,
    /// Sessions whose agent task is alive.
    /// Each entry carries the generation it was registered with, so an agent
    /// that exits late cannot unregister the one that replaced it.
    live: Mutex<HashMap<String, (u64, mpsc::UnboundedSender<Command>)>>,
    generation: AtomicU64,
    /// Work that outlives a request and writes to the store: chat tasks and
    /// preparing and removing worktrees. [`Self::shutdown`] waits for it.
    tasks: Mutex<JoinSet<()>>,
    /// Raised by [`Self::shutdown`]: no new agent or worktree removal
    /// starts, and background loops ([`Self::stopped`]) end.
    stop: watch::Sender<bool>,
    /// Held while a scheduled end is checked and carried out, and while one
    /// is called off (a message, Undo), so a chat whose end was just called
    /// off is never ended.
    end_lock: tokio::sync::Mutex<()>,
    /// Set once the daemon listens: agents started before get no tools.
    agent_tools: OnceLock<AgentTools>,
    /// See [`Self::set_bot_plugins`].
    bot_plugins: Mutex<HashMap<String, Vec<String>>>,
    me: Weak<Sessions>,
}

/// `SpawnSessionRequest`, the parts this port uses.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpawnInput {
    #[serde(default)]
    pub project_id: String,
    /// Rust-only: `chat` for a plain chat (no project, no coding tools); a
    /// coding chat in a project otherwise (`code`, or left out).
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    /// The model to start with (as the agent names it); the agent's default otherwise.
    #[serde(default)]
    pub model: Option<String>,
    /// Go's approval mode to start with: `default`, `accept-edits`, `auto`
    /// or `bypass-permissions`.
    #[serde(default)]
    pub permission_mode: Option<String>,
    /// Rust-only: start in plan mode.
    #[serde(default)]
    pub plan_mode: Option<bool>,
    /// Rust-only: images and uploaded files (their ids) sent with `prompt`,
    /// as in [`SendInput`].
    #[serde(default)]
    pub attachments: Vec<ImageInput>,
    #[serde(default)]
    pub files: Vec<String>,
    /// Rust-only: the sender's IANA timezone and region (`sv-SE`), told to a
    /// plain chat's agent with the time (see [`crate::sent`]).
    #[serde(default)]
    pub time_zone: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
}

/// `SendConversationMessageRequest`, the parts this port uses.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendInput {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub client_message_id: Option<String>,
    /// Images sent with the text (`ConversationImageContentRequest`).
    #[serde(default)]
    pub attachments: Vec<ImageInput>,
    /// Rust-only: ids of files uploaded for this message (see
    /// [`crate::attachments`]).
    #[serde(default)]
    pub files: Vec<String>,
    /// Rust-only: the sender's IANA timezone and region (`sv-SE`), told to a
    /// plain chat's agent with the time (see [`crate::sent`]).
    #[serde(default)]
    pub time_zone: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
}

/// One image: its MIME type and base64 data.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInput {
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub data: String,
}

/// What a message may carry: how many images and files together, and how big
/// an image may be as base64 (the size Claude's API counts against its 5 MiB limit).
pub const MAX_ATTACHMENTS: usize = 10;
pub const MAX_ATTACHMENT_BASE64: usize = 5 * 1024 * 1024;
/// The image types agents take.
const IMAGE_TYPES: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp"];
/// The largest send request: every image at its limit, plus the text.
pub const MAX_SEND_BODY: usize = MAX_ATTACHMENTS * MAX_ATTACHMENT_BASE64 + 1024 * 1024;

/// How long a chat marked done waits before the daemon ends it for good: a
/// mistaken click can still be taken back, and the worktree outlives the day.
pub const END_DELAY: chrono::TimeDelta = chrono::TimeDelta::hours(12);

/// How often the daemon looks for chats whose end is due.
const END_SWEEP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Checked images, as the agent is sent them.
fn prompt_images(images: Vec<ImageInput>) -> Result<Vec<PromptImage>, ApiError> {
    check_attachments(&images)?;
    Ok(images
        .into_iter()
        .map(|i| PromptImage {
            mime_type: i.mime_type,
            data: i.data,
        })
        .collect())
}

/// Refuses images an agent would not take (the Go daemon's error codes).
fn check_attachments(images: &[ImageInput]) -> Result<(), ApiError> {
    if images.len() > MAX_ATTACHMENTS {
        return Err(ApiError::bad_request(
            "TOO_MANY_ATTACHMENTS",
            format!("A message can carry at most {MAX_ATTACHMENTS} images."),
        ));
    }
    for image in images {
        if !IMAGE_TYPES.contains(&image.mime_type.as_str()) {
            return Err(ApiError::bad_request(
                "UNSUPPORTED_ATTACHMENT_TYPE",
                "Images must be PNG, JPEG, GIF or WebP.",
            ));
        }
        if image.data.is_empty() {
            return Err(ApiError::bad_request(
                "INVALID_ATTACHMENT_DATA",
                "An image is empty.",
            ));
        }
        if !is_base64(&image.data) {
            return Err(ApiError::bad_request(
                "INVALID_ATTACHMENT_DATA",
                "An image's data is not valid base64.",
            ));
        }
        if image.data.len() > MAX_ATTACHMENT_BASE64 {
            return Err(ApiError::bad_request(
                "ATTACHMENT_TOO_LARGE",
                "An image is larger than 5 MiB.",
            ));
        }
    }
    Ok(())
}

/// Standard base64 with padding, as agents expect it.
fn is_base64(data: &str) -> bool {
    let bytes = data.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return false;
    }
    let body = data.trim_end_matches('=');
    bytes.len() - body.len() <= 2
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveInput {
    #[serde(default)]
    pub decision_id: String,
    /// Rust-only: the answers to a question request (the approval's
    /// `detail.questions`), question text → the chosen label or the user's own
    /// words, or a list of them for a multi-select question.
    #[serde(default)]
    pub answers: Option<Value>,
}

fn not_found() -> ApiError {
    ApiError::not_found("SESSION_NOT_FOUND", "Unknown session")
}

/// `UNKNOWN_HARNESS`: 404 for a path segment, 400 for a request field.
fn unknown_harness(id: &str, in_path: bool) -> ApiError {
    let message = format!(
        "Unknown agent {id:?}: supported agents are {}.",
        Harness::supported()
    );
    if in_path {
        ApiError::not_found("UNKNOWN_HARNESS", message)
    } else {
        ApiError::bad_request("UNKNOWN_HARNESS", message)
    }
}

fn terminated() -> ApiError {
    ApiError::conflict("SESSION_TERMINATED", "This chat has ended.")
}

/// Whether a chat's stored commands are a list to use: an agent that
/// reported none (`[]`) is treated like one that has not reported yet.
fn has_commands(stored: &str) -> bool {
    !stored.is_empty() && stored != "[]"
}

fn internal(e: anyhow::Error) -> ApiError {
    ApiError::internal_cause(
        "SESSION_STORE_FAILED",
        "Failed to read or write the session",
        &e,
    )
}

impl Sessions {
    pub fn new(store: Store, agents: AgentSettings, worktrees_root: PathBuf) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            store,
            agents,
            chats_root: worktrees_root
                .parent()
                .map(|data| data.join("chats"))
                .unwrap_or_else(|| worktrees_root.join("chats")),
            bots_root: worktrees_root
                .parent()
                .unwrap_or(&worktrees_root)
                .join("bots"),
            attachments: Attachments::new(
                worktrees_root
                    .parent()
                    .unwrap_or(&worktrees_root)
                    .join("attachments"),
            ),
            worktrees: Worktrees::new(worktrees_root),
            live: Mutex::new(HashMap::new()),
            generation: AtomicU64::new(0),
            tasks: Mutex::new(JoinSet::new()),
            stop: watch::channel(false).0,
            end_lock: tokio::sync::Mutex::new(()),
            agent_tools: OnceLock::new(),
            bot_plugins: Mutex::default(),
            me: me.clone(),
        })
    }

    pub fn attachments(&self) -> &Attachments {
        &self.attachments
    }

    /// Runs `task` in the background, tracked for [`Self::shutdown`]. A task
    /// that loops should end once [`Self::stopped`] resolves.
    pub(crate) fn spawn_task(&self, task: impl Future<Output = ()> + Send + 'static) {
        let mut tasks = self.tasks.lock().expect("tasks lock");
        // Forget finished tasks, so the set holds only running ones.
        while tasks.try_join_next().is_some() {}
        tasks.spawn(task);
    }

    /// Gives the agents of coding chats started from now on orc's own tools.
    pub fn set_agent_tools(&self, tools: AgentTools) {
        let _ = self.agent_tools.set(tools);
    }

    /// The plugins each bot has, for its agents started from now on. A bot
    /// that only had some before is there with none.
    pub(crate) fn set_bot_plugins(&self, plugins: HashMap<String, Vec<String>>) {
        *self.bot_plugins.lock().expect("plugins lock") = plugins;
    }

    pub(crate) fn agent_tools(&self) -> Option<&AgentTools> {
        self.agent_tools.get()
    }

    pub(crate) fn stopping(&self) -> bool {
        *self.stop.borrow()
    }

    /// Resolves once [`Self::shutdown`] has begun.
    pub(crate) async fn stopped(&self) {
        let _ = self.stop.subscribe().wait_for(|stopping| *stopping).await;
    }

    /// Stops every chat's agent and waits, up to `grace`, for the background
    /// work to finish; what is still running then is aborted. Call once the
    /// HTTP server has stopped and before the store is closed.
    ///
    /// The daemon's instance lock is released after this. Without it, chat
    /// tasks outlived the daemon (in a process that keeps running, such as
    /// the tests) and went on writing to the database a newly started daemon
    /// had opened.
    ///
    /// A stopped chat records nothing, as when the process exits: the next
    /// daemon finds its chats live and treats them as after a restart.
    pub async fn shutdown(&self, grace: Duration) {
        self.stop.send_replace(true);
        // A chat task with no command senders left kills its agent and ends.
        drop(std::mem::take(&mut *self.live.lock().expect("live lock")));
        let deadline = tokio::time::Instant::now() + grace;
        // Taken in rounds: preparing a worktree can still start its chat task.
        loop {
            let mut tasks = std::mem::take(&mut *self.tasks.lock().expect("tasks lock"));
            if tasks.is_empty() {
                break;
            }
            let drained = tokio::time::timeout_at(deadline, async {
                while tasks.join_next().await.is_some() {}
            })
            .await;
            if drained.is_err() {
                tracing::warn!(
                    tasks = tasks.len(),
                    "background work did not stop in time; aborting it"
                );
                tasks.shutdown().await;
            }
        }
    }

    /// At start-up no agent runs: sessions that were live are marked exited
    /// and their open turns closed (resuming them is a later phase).
    pub async fn recover(&self) -> anyhow::Result<()> {
        let (closed, _) = self
            .store
            .write(|c| {
                let closed = sessions::close_out_after_restart(c, Utc::now())?;
                let mut events = Vec::new();
                for s in &closed {
                    events.extend(updated_event(c, &s.id)?);
                }
                Ok((closed.len(), events))
            })
            .await?;
        if closed > 0 {
            tracing::info!(
                sessions = closed,
                "marked chats from before the restart as exited"
            );
        }
        let all = self.store.read(|c| sessions::list(c, None)).await?;
        // The same for ended chats' files, and uploads no message used.
        self.attachments.sweep_staged();
        for ended in all.iter().filter(|s| s.is_terminated) {
            self.attachments.remove_session(&ended.id);
        }
        // An ended chat whose worktree is still in place: the daemon stopped
        // before removing it, or the removal failed. Try again.
        let leftovers = all.into_iter().filter(|s| {
            s.is_terminated
                && (s.workspace_kind == workspace::KIND_WORKTREE || is_chat(s) || is_bot(s))
                && s.workspace_state == workspace::READY
        });
        for session in leftovers {
            self.retire_worktree_later(session);
        }
        Ok(())
    }

    fn sender(&self, id: &str) -> Option<mpsc::UnboundedSender<Command>> {
        self.live
            .lock()
            .expect("live lock")
            .get(id)
            .map(|(_, sender)| sender.clone())
    }

    /// How to start `session`'s agent with the permission `mode`.
    fn agent_launch(&self, session: &SessionRecord, mode: &str) -> chat::AgentLaunch {
        let harness = Harness::of_record(&session.harness);
        // There before the agent starts, which is when it is given access to
        // it: files can come with any later message.
        // A bot's task reads the files the user gave the bot, whose folder it works in.
        let files = match task_owner(session) {
            Some(bot) if is_bot_task(session) => self.attachments.session_dir(bot),
            _ => self.attachments.session_dir(&session.id),
        };
        if let Err(err) = std::fs::create_dir_all(&files) {
            tracing::warn!(session = %session.id, error = %err, "could not create the chat's attachments folder");
        }
        let bot = match task_owner(session) {
            Some(bot) if is_bot_task(session) => bot,
            _ => &session.id,
        };
        let plugins = self.bot_plugins.lock().expect("plugins lock");
        let guard_pages = plugins.contains_key(bot);
        let plugins = plugins.get(bot).cloned().unwrap_or_default();
        let reading = crate::plugins::reading_tools(plugins.iter());
        let mut mcp_servers = Vec::new();
        if let (Some(tools), Ok(orcd)) = (self.agent_tools(), self.agents.orcd()) {
            if !is_chat(session) && !is_bot_task(session) {
                mcp_servers.push(tools.server(orcd.clone(), &session.id));
            }
            for plugin in &plugins {
                mcp_servers.push(tools.plugin_server(orcd.clone(), &session.id, plugin));
            }
        }
        chat::AgentLaunch {
            harness,
            spec: self
                .agents
                .launch(harness, Path::new(&session.workspace_path), mode),
            session_meta: if is_chat(session) {
                agent::chat_session_meta(harness, &files)
            } else if is_bot(session) {
                let who = &session.instructions;
                agent::bot_session_meta(harness, "bot", &files, who, &reading, guard_pages)
            } else if is_bot_task(session) {
                let who = &session.instructions;
                agent::bot_session_meta(harness, "botTask", &files, who, &reading, guard_pages)
            } else {
                agent::session_meta(harness, mode, &files)
            },
            mcp_servers,
        }
    }

    /// Starts a chat's agent task and registers it. Call with the registry
    /// locked, after checking no agent is registered for the chat.
    fn start_agent(
        &self,
        live: &mut HashMap<String, (u64, mpsc::UnboundedSender<Command>)>,
        session: &SessionRecord,
        resume: Option<String>,
        first_turn: Option<(String, Prompt)>,
    ) {
        let (generation, rx) = self.register(live, &session.id);
        self.spawn_actor(session, generation, resume, first_turn, rx);
    }

    /// Registers a chat's command channel, before its agent task exists.
    /// Call with the registry locked; returns the registration's generation
    /// and the receiver to hand to [`Self::spawn_actor`].
    fn register(
        &self,
        live: &mut HashMap<String, (u64, mpsc::UnboundedSender<Command>)>,
        id: &str,
    ) -> (u64, mpsc::UnboundedReceiver<Command>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        live.insert(id.to_string(), (generation, tx));
        (generation, rx)
    }

    /// Drops a chat's registration unless a newer one replaced it.
    fn unregister(&self, id: &str, generation: u64) {
        let mut live = self.live.lock().expect("live lock");
        if live.get(id).is_some_and(|(g, _)| *g == generation) {
            live.remove(id);
        }
    }

    /// Starts the agent task for a registered chat.
    fn spawn_actor(
        &self,
        session: &SessionRecord,
        generation: u64,
        resume: Option<String>,
        first_turn: Option<(String, Prompt)>,
        rx: mpsc::UnboundedReceiver<Command>,
    ) {
        // Stopping: dropping `rx` leaves the chat as a restart finds it.
        if self.stopping() {
            self.unregister(&session.id, generation);
            return;
        }
        let me = self.me.clone();
        let id = session.id.clone();
        let (renewing, renewed) = (self.me.clone(), session.id.clone());
        self.spawn_task(chat::task(
            session.id.clone(),
            self.store.clone(),
            chat::Launch {
                first: self.agent_launch(session, &session.permission_mode),
                renew: Box::new(move || {
                    let (me, id) = (renewing.clone(), renewed.clone());
                    Box::pin(async move {
                        let me = me.upgrade()?;
                        let session = me.load(&id).await.ok()?;
                        Some(me.agent_launch(&session, &session.permission_mode))
                    })
                }),
            },
            resume,
            first_turn,
            rx,
            Box::new(move || {
                if let Some(me) = me.upgrade() {
                    me.unregister(&id, generation);
                }
            }),
        ));
    }

    async fn load(&self, id: &str) -> Result<SessionRecord, ApiError> {
        let id = id.to_string();
        self.store
            .read(move |c| sessions::get(c, &id))
            .await
            .map_err(internal)?
            .ok_or_else(not_found)
    }

    pub async fn create(&self, input: SpawnInput) -> Result<(Value, usize), ApiError> {
        match input.kind.as_deref().map(str::trim) {
            None | Some("" | "code") => {}
            Some(KIND_CHAT_INPUT) => return self.create_chat(input).await,
            Some(other) => {
                return Err(ApiError::bad_request(
                    "KIND_NOT_SUPPORTED",
                    format!("Unknown chat kind {other:?}: use \"code\" or \"chat\"."),
                ));
            }
        }
        let project_id = input.project_id.trim().to_string();
        if project_id.is_empty() {
            return Err(ApiError::bad_request(
                "PROJECT_ID_REQUIRED",
                "projectId is required",
            ));
        }
        let harness = match input
            .harness
            .as_deref()
            .map(str::trim)
            .filter(|h| !h.is_empty())
        {
            None => Harness::ClaudeCode,
            Some(h) => Harness::parse(h).ok_or_else(|| unknown_harness(h, false))?,
        };
        if let Some(mode) = input
            .mode
            .as_deref()
            .filter(|m| !m.is_empty() && *m != "chat")
        {
            return Err(ApiError::bad_request(
                "MODE_NOT_SUPPORTED",
                format!("Only chat sessions are supported so far, not {mode}."),
            ));
        }
        let display_name = input
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string);
        if display_name
            .as_ref()
            .is_some_and(|n| n.chars().count() > MAX_DISPLAY_NAME_LEN)
        {
            return Err(ApiError::bad_request(
                "DISPLAY_NAME_TOO_LONG",
                format!("Display name must be {MAX_DISPLAY_NAME_LEN} characters or fewer"),
            ));
        }
        let images = prompt_images(input.attachments)?;
        let files = self.attachments.staged(&input.files, images.len())?;
        let prompt = match input.prompt.filter(|p| !p.trim().is_empty()) {
            Some(prompt) => Some(
                self.canonical_text(prompt, harness.id(), &project_id, "")
                    .await?,
            ),
            None => None,
        };
        // Checked against what the agent last offered; applied when it starts.
        let wanted = settings::resolve(
            harness,
            &SettingsInput {
                model: input.model,
                approval_mode: input.permission_mode,
                plan_mode: input.plan_mode,
            },
            "",
            &self.agent_catalog(harness.id()).await?,
        )?;

        let project = self
            .store
            .get_project(&project_id)
            .await
            .map_err(internal)?
            .filter(|p| p.archived_at.is_none())
            .ok_or_else(|| ApiError::not_found("PROJECT_NOT_FOUND", "Unknown project"))?;
        if !projects::is_dir(Path::new(&project.path)) {
            return Err(ApiError::conflict(
                "PROJECT_FOLDER_MISSING",
                "The project's folder is missing.",
            ));
        }

        let prefix = projects::resolve_session_prefix(&project);
        let repo = PathBuf::from(&project.path);
        let explicit = display_name.is_some();
        let name = display_name.unwrap_or_default();
        let project_for_id = project_id.clone();
        let managed_root = self.worktrees.managed_root().to_path_buf();
        // The id names the branch and the folder, so it is reserved first,
        // with the first message. The chat is announced and answered at once;
        // its worktree is prepared and its agent started in the background
        // (see [`Self::provision`]). A failure is recorded on the chat.
        let first = first_message(&prompt, images, files);
        let delivery = self.attachments.delivery();
        let delivering = delivery.clone();
        let ((session, first_turn), _) = self
            .store
            .write(move |c| {
                let now = Utc::now();
                // An id another chat already has (a plain chat's `chat-<n>`
                // for a project prefixed `chat`) is skipped.
                let mut number = sessions::next_number(c, &project_for_id)?;
                while sessions::get(c, &format!("{prefix}-{number}"))?.is_some() {
                    number += 1;
                }
                let id = format!("{prefix}-{number}");
                let path = managed_root.join(&project_for_id).join(&id);
                let record = SessionRecord {
                    id: id.clone(),
                    project_id: project_for_id.clone(),
                    number,
                    display_name: name,
                    display_name_explicit: explicit,
                    harness: harness.id().into(),
                    workspace_path: path.display().to_string(),
                    branch: String::new(),
                    base_ref: String::new(),
                    base_sha: String::new(),
                    workspace_kind: workspace::KIND_WORKTREE.into(),
                    workspace_state: workspace::PREPARING.into(),
                    workspace_note: workspace::NOTE_PREPARING.into(),
                    activity_state: activity::STARTING.into(),
                    is_terminated: false,
                    provider_session_id: String::new(),
                    provision_error: String::new(),
                    last_turn_error: String::new(),
                    latest_sequence: 0,
                    created_at: now,
                    updated_at: now,
                    last_activity_at: now,
                    hibernated_at: None,
                    done_at: None,
                    ends_at: None,
                    model: wanted.model.unwrap_or_default(),
                    permission_mode: wanted.mode.unwrap_or_default(),
                    config_options: String::new(),
                    commands: String::new(),
                    instructions: String::new(),
                    context_used: 0,
                    context_window: 0,
                };
                sessions::insert(c, &record)?;
                let first_turn = match first {
                    Some((turn, message)) => {
                        let prompt = delivering.deliver(c, &id, &turn, "", message)?;
                        Some((turn, prompt))
                    }
                    None => None,
                };
                let created = NewEvent {
                    project_id: project_for_id.clone(),
                    session_id: Some(id.clone()),
                    event_type: "session_created",
                    payload: json!({
                        "id": &id,
                        "sessionId": &id,
                        "projectId": &project_for_id,
                    }),
                };
                let session = sessions::get(c, &id)?.expect("just inserted");
                Ok(((session, first_turn), vec![created]))
            })
            .await
            .inspect_err(|_| delivery.undo())
            .map_err(internal)?;

        // Registered now, so messages, settings changes and an end sent while
        // the worktree is prepared wait for the agent instead of racing it.
        let (generation, commands) = {
            let mut live = self.live.lock().expect("live lock");
            self.register(&mut live, &session.id)
        };
        if let Some(me) = self.me.upgrade() {
            let session = session.clone();
            self.spawn_task(async move {
                me.provision(session, repo, generation, first_turn, commands)
                    .await;
            });
        }
        let prompt_bytes = prompt.map(|p| p.len()).unwrap_or(0);
        Ok((session_view(&session), prompt_bytes))
    }

    /// A plain chat: no project and no worktree. Its agent runs in an empty
    /// folder of its own with the chat profile (web search and fetch only,
    /// a chat system prompt), and starts at once.
    async fn create_chat(&self, input: SpawnInput) -> Result<(Value, usize), ApiError> {
        let harness = match input
            .harness
            .as_deref()
            .map(str::trim)
            .filter(|h| !h.is_empty())
        {
            None => Harness::ClaudeCode,
            Some(h) => Harness::parse(h).ok_or_else(|| unknown_harness(h, false))?,
        };
        if !agent::supports_chat(harness) {
            return Err(ApiError::bad_request(
                "HARNESS_NOT_SUPPORTED",
                format!(
                    "Plain chats run on Claude Code for now, not {}.",
                    harness.id()
                ),
            ));
        }
        let display_name = input
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string);
        if display_name
            .as_ref()
            .is_some_and(|n| n.chars().count() > MAX_DISPLAY_NAME_LEN)
        {
            return Err(ApiError::bad_request(
                "DISPLAY_NAME_TOO_LONG",
                format!("Display name must be {MAX_DISPLAY_NAME_LEN} characters or fewer"),
            ));
        }
        let images = prompt_images(input.attachments)?;
        let files = self.attachments.staged(&input.files, images.len())?;
        let prompt = input.prompt.filter(|p| !p.trim().is_empty());
        // No permission or plan mode: a chat's tools only read the web, and
        // the driver allows them up front.
        let model = self.offered_model(harness, input.model).await?;
        let mut first = first_message(&prompt, images, files);
        if let Some((_, message)) = &mut first {
            message.context = Some(sent::note(
                Utc::now(),
                input.time_zone.as_deref(),
                input.locale.as_deref(),
            ));
        }
        let session = self
            .open(
                NewSession {
                    kind: Kind::Chat,
                    folder: None,
                    display_name,
                    harness,
                    model,
                    instructions: String::new(),
                    first,
                },
                |_, _| Ok(Vec::new()),
            )
            .await?;
        let prompt_bytes = prompt.map(|p| p.len()).unwrap_or(0);
        Ok((session_view(&session), prompt_bytes))
    }

    /// Opens a session without a project, in a folder of its own, and starts
    /// its agent (a bot's only with a first message). `also` runs in the
    /// write that creates it, for what belongs with it.
    pub(crate) async fn open(
        &self,
        new: NewSession,
        also: impl FnOnce(&rusqlite::Connection, &SessionRecord) -> anyhow::Result<Vec<NewEvent>>
        + Send
        + 'static,
    ) -> Result<SessionRecord, ApiError> {
        let NewSession {
            kind,
            folder,
            display_name,
            harness,
            model,
            instructions,
            mut first,
        } = new;
        let starts = kind != Kind::Bot || first.is_some();
        let root = match kind {
            Kind::Chat => self.chats_root.clone(),
            Kind::Bot | Kind::BotTask => self.bots_root.clone(),
        };
        let delivery = self.attachments.delivery();
        let delivering = delivery.clone();
        let ((session, first_turn), _) = self
            .store
            .write(move |c| {
                let now = Utc::now();
                // Numbered apart from every project; an id a project's chat
                // already has (a project prefixed `chat`) is skipped.
                let prefix = kind.prefix();
                let mut number = sessions::next_number(c, "")?;
                while sessions::get(c, &format!("{prefix}-{number}"))?.is_some() {
                    number += 1;
                }
                let id = format!("{prefix}-{number}");
                let path = folder.unwrap_or_else(|| root.join(&id));
                let record = SessionRecord {
                    id: id.clone(),
                    project_id: String::new(),
                    number,
                    display_name_explicit: display_name.is_some(),
                    display_name: display_name.unwrap_or_default(),
                    harness: harness.id().into(),
                    workspace_path: path.display().to_string(),
                    branch: String::new(),
                    base_ref: String::new(),
                    base_sha: String::new(),
                    workspace_kind: kind.workspace().into(),
                    workspace_state: workspace::READY.into(),
                    workspace_note: String::new(),
                    activity_state: if starts {
                        activity::STARTING.into()
                    } else {
                        activity::IDLE.into()
                    },
                    is_terminated: false,
                    provider_session_id: String::new(),
                    provision_error: String::new(),
                    last_turn_error: String::new(),
                    latest_sequence: 0,
                    created_at: now,
                    updated_at: now,
                    last_activity_at: now,
                    hibernated_at: None,
                    done_at: None,
                    ends_at: None,
                    model,
                    permission_mode: String::new(),
                    config_options: String::new(),
                    commands: String::new(),
                    instructions,
                    context_used: 0,
                    context_window: 0,
                };
                sessions::insert(c, &record)?;
                let first_turn = match first.take() {
                    Some((turn, message)) => {
                        let prompt = delivering.deliver(c, &id, &turn, "", message)?;
                        Some((turn, prompt))
                    }
                    None => None,
                };
                let session = sessions::get(c, &id)?.expect("just inserted");
                let mut events = vec![NewEvent {
                    project_id: String::new(),
                    session_id: Some(id.clone()),
                    event_type: "session_created",
                    payload: json!({ "id": &id, "sessionId": &id, "projectId": "" }),
                }];
                events.extend(also(c, &session)?);
                Ok(((session, first_turn), events))
            })
            .await
            .inspect_err(|_| delivery.undo())
            .map_err(internal)?;

        // Without its folder the agent cannot start: say why on the chat, as a
        // coding chat whose worktree failed does, and fail the first turn.
        if let Err(err) = self.prepare_workspace(&session).await {
            tracing::warn!(session = %session.id, error = %err.message, "could not create the chat's folder");
            let (id, message) = (session.id.clone(), err.message);
            let turn = first_turn.map(|(t, _)| t);
            let (session, _) = self
                .store
                .write(move |c| {
                    let now = Utc::now();
                    if let Some(turn) = &turn {
                        conversation::finish_turn(
                            c,
                            turn,
                            "failed",
                            &message,
                            "CHAT_FOLDER_MISSING",
                            now,
                        )?;
                    }
                    sessions::update(
                        c,
                        &id,
                        &SessionPatch {
                            activity_state: Some(activity::EXITED.into()),
                            provision_error: Some(message.clone()),
                            ..Default::default()
                        },
                        now,
                    )?;
                    let session = sessions::get(c, &id)?.expect("just inserted");
                    Ok((session, updated_event(c, &id)?))
                })
                .await
                .map_err(internal)?;
            return Ok(session);
        }
        if starts {
            let mut live = self.live.lock().expect("live lock");
            self.start_agent(&mut live, &session, None, first_turn);
        }
        Ok(session)
    }

    /// The model to start a session without a project with: `model` where
    /// the agent offers it (its default for an empty one).
    pub(crate) async fn offered_model(
        &self,
        harness: Harness,
        model: Option<String>,
    ) -> Result<String, ApiError> {
        let input = SettingsInput {
            model,
            approval_mode: None,
            plan_mode: None,
        };
        let catalog = self.agent_catalog(harness.id()).await?;
        let wanted = settings::resolve(harness, &input, "", &catalog)?;
        Ok(wanted.model.unwrap_or_default())
    }

    /// Prepares a new chat's worktree, then starts its agent with the first
    /// message and whatever was sent meanwhile. A failure fails those turns
    /// and records why on the chat.
    async fn provision(
        &self,
        session: SessionRecord,
        repo: PathBuf,
        generation: u64,
        first_turn: Option<(String, Prompt)>,
        mut commands: mpsc::UnboundedReceiver<Command>,
    ) {
        let session_id = session.id.clone();
        let worktree = match self
            .worktrees
            .create(&repo, &session.project_id, &session_id)
            .await
        {
            Ok(worktree) => worktree,
            Err(err) => {
                tracing::warn!(session = %session_id, error = %err, "could not create the worktree");
                self.unregister(&session_id, generation);
                commands.close();
                let mut turns: Vec<String> = first_turn.into_iter().map(|(t, _)| t).collect();
                // Other commands are dropped unanswered: their callers see the
                // agent gone (an end then marks the chat ended itself).
                while let Ok(command) = commands.try_recv() {
                    if let Command::Enqueue { turn_id, .. } = command {
                        turns.push(turn_id);
                    }
                }
                let id = session_id.clone();
                if let Err(store_err) = self
                    .store
                    .write(move |c| {
                        let now = Utc::now();
                        for turn in &turns {
                            conversation::finish_turn(
                                c,
                                turn,
                                "failed",
                                &err,
                                "WORKTREE_CREATE_FAILED",
                                now,
                            )?;
                        }
                        sessions::update(
                            c,
                            &id,
                            &SessionPatch {
                                activity_state: Some(activity::EXITED.into()),
                                provision_error: Some(err.clone()),
                                workspace_state: Some(String::new()),
                                workspace_note: Some(err),
                                ..Default::default()
                            },
                            now,
                        )?;
                        Ok(((), updated_event(c, &id)?))
                    })
                    .await
                {
                    tracing::warn!(
                        session = %session_id,
                        error = %format!("{store_err:#}"),
                        "could not record the worktree failure"
                    );
                }
                return;
            }
        };

        let workspace = worktree.path.display().to_string();
        let branch = worktree.branch.clone();
        let base_ref = worktree.base_ref.clone();
        let base_sha = worktree.base_sha.clone();
        let id_for_write = session_id.clone();
        let stored = self
            .store
            .write(move |c| {
                sessions::update(
                    c,
                    &id_for_write,
                    &SessionPatch {
                        workspace_path: Some(workspace),
                        branch: Some(branch),
                        base_ref: Some(base_ref),
                        base_sha: Some(base_sha),
                        workspace_kind: Some(workspace::KIND_WORKTREE.into()),
                        workspace_state: Some(workspace::READY.into()),
                        workspace_note: Some(String::new()),
                        ..Default::default()
                    },
                    Utc::now(),
                )?;
                let session = sessions::get(c, &id_for_write)?.expect("just inserted");
                Ok((session, updated_event(c, &id_for_write)?))
            })
            .await;
        let session = match stored {
            Ok((session, _)) => session,
            Err(err) => {
                tracing::warn!(
                    session = %session_id,
                    error = %format!("{err:#}"),
                    "could not record the new worktree"
                );
                self.unregister(&session_id, generation);
                return;
            }
        };
        self.spawn_actor(&session, generation, None, first_turn, commands);
    }

    pub async fn list(&self, project: Option<String>) -> Result<Vec<Value>, ApiError> {
        let rows = self
            .store
            .read(move |c| sessions::list(c, project.as_deref().filter(|p| !p.is_empty())))
            .await
            .map_err(internal)?;
        // Bots have a list of their own ([`crate::bots`]).
        Ok(rows
            .iter()
            .filter(|s| !is_bot(s) && !is_bot_task(s))
            .map(session_view)
            .collect())
    }

    pub async fn get(&self, id: &str) -> Result<Value, ApiError> {
        Ok(session_view(&self.load(id).await?))
    }

    /// Ends a chat: stops its agent, cancels what is open, marks it terminated.
    /// Answers once the chat is ended; its worktree is removed afterwards
    /// (see [`Self::retire_worktree_later`]).
    pub async fn terminate(&self, id: &str) -> Result<(), ApiError> {
        let session = self.load(id).await?;
        if let Some(sender) = self.sender(id) {
            let (reply, done) = oneshot::channel();
            // Unanswered: the chat never got an agent (its worktree failed),
            // so it is marked ended here.
            if sender.send(Command::Terminate { reply }).is_ok() && done.await.is_ok() {
                self.retire_worktree_later(self.load(id).await.unwrap_or(session));
                return Ok(());
            }
        }
        let session = self.load(id).await.unwrap_or(session);
        if !session.is_terminated {
            let id = id.to_string();
            self.store
                .write(move |c| {
                    sessions::update(
                        c,
                        &id,
                        &SessionPatch {
                            is_terminated: Some(true),
                            activity_state: Some(activity::EXITED.into()),
                            ..Default::default()
                        },
                        Utc::now(),
                    )?;
                    Ok(((), updated_event(c, &id)?))
                })
                .await
                .map_err(internal)?;
        }
        self.retire_worktree_later(session);
        Ok(())
    }

    /// Archives a chat (the API calls it done), or reopens it. Only the label
    /// changes: a running agent keeps running, and a message reopens the chat.
    /// Archiving calls off a scheduled end: the two are exclusive. An ended
    /// chat cannot be archived; it can still be reopened.
    pub async fn set_done(&self, id: &str, done: bool) -> Result<Value, ApiError> {
        let _calling_off = self.end_lock.lock().await;
        let session = self.load(id).await?;
        if done && session.is_terminated {
            return Err(terminated());
        }
        if session.done_at.is_some() == done && !(done && session.ends_at.is_some()) {
            return Ok(session_view(&session));
        }
        let sid = id.to_string();
        let (session, _) = self
            .store
            .write(move |c| {
                let patch = SessionPatch {
                    done: Some(done),
                    ends_at: done.then_some(None),
                    ..Default::default()
                };
                let session = sessions::update(c, &sid, &patch, Utc::now())?
                    .ok_or_else(|| anyhow::anyhow!("session vanished"))?;
                Ok((session, updated_event(c, &sid)?))
            })
            .await
            .map_err(internal)?;
        Ok(session_view(&session))
    }

    /// Marks a chat done for good, or takes that back: `Some` schedules the
    /// chat to end at that time (the agent stops and the worktree is cleaned
    /// up, as `terminate` does), `None` cancels it. Nothing else happens
    /// until then; a message cancels it too. Scheduling unarchives the chat:
    /// the two are exclusive, so taking it back always reopens it. An ended
    /// chat cannot be scheduled.
    pub async fn schedule_end(
        &self,
        id: &str,
        at: Option<DateTime<Utc>>,
    ) -> Result<Value, ApiError> {
        let _calling_off = self.end_lock.lock().await;
        let session = self.load(id).await?;
        if session.is_terminated {
            return Err(terminated());
        }
        // An earlier schedule keeps its time.
        if at.is_some() == session.ends_at.is_some() && !(at.is_some() && session.done_at.is_some())
        {
            return Ok(session_view(&session));
        }
        let sid = id.to_string();
        let (session, _) = self
            .store
            .write(move |c| {
                let patch = SessionPatch {
                    ends_at: Some(at),
                    done: at.is_some().then_some(false),
                    ..Default::default()
                };
                let session = sessions::update(c, &sid, &patch, Utc::now())?
                    .ok_or_else(|| anyhow::anyhow!("session vanished"))?;
                Ok((session, updated_event(c, &sid)?))
            })
            .await
            .map_err(internal)?;
        Ok(session_view(&session))
    }

    /// Ends the chats whose scheduled end is at or before `now`. Returns their ids.
    pub async fn end_due(&self, now: DateTime<Utc>) -> Vec<String> {
        let due = match self.store.read(move |c| sessions::due_to_end(c, now)).await {
            Ok(ids) => ids,
            Err(err) => {
                tracing::warn!(error = %err, "could not read the chats due to end");
                return Vec::new();
            }
        };
        let mut ended = Vec::new();
        for id in due {
            // Checked again under the lock: a message or Undo since the read calls it off.
            let _ending = self.end_lock.lock().await;
            let still_due = matches!(
                self.load(&id).await,
                Ok(s) if !s.is_terminated && s.ends_at.is_some_and(|at| at <= now)
            );
            if !still_due {
                continue;
            }
            match self.terminate(&id).await {
                Ok(()) => ended.push(id),
                Err(err) => {
                    tracing::warn!(session = %id, error = ?err, "could not end a chat marked done")
                }
            }
        }
        ended
    }

    /// Every minute, ends the chats marked done whose time has come (see `schedule_end`).
    pub fn spawn_end_sweeper(&self) {
        let Some(me) = self.me.upgrade() else {
            return;
        };
        self.spawn_task(async move {
            let mut tick = tokio::time::interval(END_SWEEP_INTERVAL);
            loop {
                tokio::select! {
                    _ = tick.tick() => {}
                    () = me.stopped() => return,
                }
                let ended = me.end_due(Utc::now()).await;
                if !ended.is_empty() {
                    tracing::info!(count = ended.len(), "ended chats marked done");
                }
            }
        });
    }

    /// Ends every chat of a removed project.
    pub async fn terminate_project(&self, project_id: &str) {
        let project = project_id.to_string();
        let ids = match self
            .store
            .read(move |c| sessions::list(c, Some(&project)))
            .await
        {
            Ok(rows) => rows
                .into_iter()
                .filter(|s| !s.is_terminated)
                .map(|s| s.id)
                .collect::<Vec<_>>(),
            Err(err) => {
                tracing::warn!(error = %format!("{err:#}"), "could not list the removed project's chats");
                return;
            }
        };
        for id in ids {
            let _ = self.terminate(&id).await;
        }
    }

    pub async fn snapshot(&self, id: &str) -> Result<Value, ApiError> {
        let id = id.to_string();
        let (session, conv) = self
            .store
            .read(move |c| Ok((sessions::get(c, &id)?, conversation::load(c, &id)?)))
            .await
            .map_err(internal)?;
        let session = session.ok_or_else(not_found)?;
        let live = self.sender(&session.id).is_some();
        Ok(snapshot_view(&session, &conv, live))
    }

    /// `GET .../conversation/file-diff`: one file's edits, in order, for the
    /// whole chat or one turn (see [`crate::file_diff`]).
    pub async fn file_diff(&self, id: &str, q: FileDiffQuery) -> Result<Value, ApiError> {
        let path = q.path.trim().to_string();
        if path.is_empty() {
            return Err(ApiError::bad_request(
                "WORKSPACE_PATH_REQUIRED",
                "path is required",
            ));
        }
        let id = id.to_string();
        let (session, conv) = self
            .store
            .read(move |c| Ok((sessions::get(c, &id)?, conversation::load(c, &id)?)))
            .await
            .map_err(internal)?;
        session.ok_or_else(not_found)?;
        let turn = q.turn_id.filter(|t| !t.is_empty());
        let edits = crate::file_diff::file_edits(&conv.activities, &path, turn.as_deref());
        let mut out = json!({ "path": path, "edits": edits });
        if let Some(t) = turn {
            out["turnId"] = json!(t);
        }
        Ok(out)
    }

    /// A chat and its folder, when git can be asked about it.
    async fn git_workspace(&self, id: &str) -> Result<(SessionRecord, PathBuf), ApiError> {
        let id = id.to_string();
        let session = self
            .store
            .read(move |c| sessions::get(c, &id))
            .await
            .map_err(internal)?
            .ok_or_else(not_found)?;
        let path = PathBuf::from(&session.workspace_path);
        // Without its own `.git`, git would answer for a repository around the folder.
        if !in_project(&session) || path.as_os_str().is_empty() || !path.join(".git").exists() {
            return Err(ApiError::conflict(
                "WORKTREE_MISSING",
                "This chat has no worktree.",
            ));
        }
        Ok((session, path))
    }

    /// `GET .../workspace/git` (see [`crate::workspace_git`]).
    pub async fn workspace_git(&self, id: &str) -> Result<workspace_git::Overview, ApiError> {
        let (session, path) = self.git_workspace(id).await?;
        workspace_git::overview(&path, &session.base_ref, &session.base_sha)
            .await
            .map_err(git_failed)
    }

    /// `GET .../workspace/git/file` (see [`crate::workspace_git`]).
    pub async fn workspace_git_file(
        &self,
        id: &str,
        path: &str,
    ) -> Result<workspace_git::FileChange, ApiError> {
        if path.is_empty() {
            return Err(ApiError::bad_request(
                "WORKSPACE_PATH_REQUIRED",
                "path is required",
            ));
        }
        let (_, dir) = self.git_workspace(id).await?;
        workspace_git::file_change(&dir, path)
            .await
            .map_err(git_failed)
    }

    /// `GET .../workspace/git/commit` (see [`crate::workspace_git`]).
    pub async fn workspace_git_commit(
        &self,
        id: &str,
        sha: &str,
    ) -> Result<workspace_git::CommitDetail, ApiError> {
        let (_, dir) = self.git_workspace(id).await?;
        workspace_git::commit(&dir, sha)
            .await
            .map_err(git_failed)?
            .ok_or_else(commit_not_found)
    }

    /// `GET .../workspace/git/commit/file` (see [`crate::workspace_git`]).
    pub async fn workspace_git_commit_file(
        &self,
        id: &str,
        sha: &str,
        path: &str,
    ) -> Result<workspace_git::FileChange, ApiError> {
        if path.is_empty() {
            return Err(ApiError::bad_request(
                "WORKSPACE_PATH_REQUIRED",
                "path is required",
            ));
        }
        let (_, dir) = self.git_workspace(id).await?;
        workspace_git::commit_file_change(&dir, sha, path)
            .await
            .map_err(git_failed)?
            .ok_or_else(commit_not_found)
    }

    /// `GET .../conversation/messages/{messageId}/images/{index}` (Rust-only):
    /// one image a message carries, as `{mimeType, data}` (base64).
    pub async fn message_image(
        &self,
        id: &str,
        message: &str,
        index: i64,
    ) -> Result<Value, ApiError> {
        let (id, message) = (id.to_string(), message.to_string());
        let image = self
            .store
            .read(move |c| conversation::get_attachment(c, &id, &message, index))
            .await
            .map_err(internal)?;
        let (mime_type, data) = image.ok_or_else(|| {
            ApiError::not_found("ATTACHMENT_NOT_FOUND", "This message has no such image.")
        })?;
        Ok(json!({ "mimeType": mime_type, "data": data }))
    }

    pub async fn send(&self, id: &str, input: SendInput) -> Result<Value, ApiError> {
        self.send_from("human", id, input).await
    }

    /// Sends a message that `origin` wrote: the user (`human`), or the
    /// daemon for a bot's task (`task`).
    pub(crate) async fn send_from(
        &self,
        origin: &'static str,
        id: &str,
        mut input: SendInput,
    ) -> Result<Value, ApiError> {
        if input.text.trim().is_empty() && input.attachments.is_empty() && input.files.is_empty() {
            return Err(ApiError::bad_request(
                "CHAT_MESSAGE_EMPTY",
                "The message is empty.",
            ));
        }
        let images = prompt_images(std::mem::take(&mut input.attachments))?;
        let session = self.load(id).await?;
        if session.is_terminated {
            return Err(terminated());
        }
        input.text = self
            .canonical_text(
                input.text,
                Harness::of_record(&session.harness).id(),
                &session.project_id,
                &session.commands,
            )
            .await?;
        let client_id = input
            .client_message_id
            .unwrap_or_default()
            .trim()
            .to_string();
        if !client_id.is_empty() {
            let (sid, cid) = (id.to_string(), client_id.clone());
            let existing = self
                .store
                .read(move |c| conversation::find_by_client_message_id(c, &sid, &cid))
                .await
                .map_err(internal)?;
            if let Some(message) = existing {
                let turn = message.turn_id.unwrap_or_default();
                let (sid, t) = (id.to_string(), turn.clone());
                let state = self
                    .store
                    .read(move |c| {
                        Ok(conversation::get_turn(c, &t)?
                            .filter(|t| t.session_id == sid)
                            .map(|t| t.state))
                    })
                    .await
                    .map_err(internal)?
                    .unwrap_or_default();
                return Ok(json!({ "duplicate": true, "turnId": turn, "state": state }));
            }
        }
        // After the duplicate check: a message sent again names files that
        // have already moved to the chat.
        let files = self.attachments.staged(&input.files, images.len())?;
        // A chat whose agent is not running (the daemon restarted, the agent
        // crashed or never started) is started again by the message, resuming
        // its conversation where the agent still has it. Recreate the worktree
        // first when its folder was removed, before the turn is recorded.
        let restart = self.sender(id).is_none();
        if restart {
            self.prepare_workspace(&session).await?;
        }
        let turn_id = new_id("turn");
        let message = Outgoing {
            text: input.text,
            images,
            files,
            origin,
            context: (!in_project(&session) && origin == "human").then(|| {
                sent::note(
                    Utc::now(),
                    input.time_zone.as_deref(),
                    input.locale.as_deref(),
                )
            }),
        };
        let delivery = self.attachments.delivery();
        let delivering = delivery.clone();
        let (sid, turn, cid) = (id.to_string(), turn_id.clone(), client_id);
        // A message reopens a chat that was archived, and calls off a scheduled end.
        let reopen = session.done_at.is_some();
        // Under the end lock, and read inside the write: the sweeper may be ending it right now.
        let calling_off = self.end_lock.lock().await;
        if self.load(id).await?.is_terminated {
            // The sweeper ended it just before this message got the lock.
            return Err(terminated());
        }
        let (prompt, _) = self
            .store
            .write(move |c| {
                let unschedule = sessions::get(c, &sid)?.is_some_and(|s| s.ends_at.is_some());
                let prompt = delivering.deliver(c, &sid, &turn, &cid, message)?;
                if restart || reopen || unschedule {
                    sessions::update(
                        c,
                        &sid,
                        &SessionPatch {
                            activity_state: restart.then(|| activity::STARTING.into()),
                            done: reopen.then_some(false),
                            ends_at: unschedule.then_some(None),
                            ..Default::default()
                        },
                        Utc::now(),
                    )?;
                }
                Ok((prompt, updated_event(c, &sid)?))
            })
            .await
            .inspect_err(|_| delivery.undo())
            .map_err(internal)?;
        drop(calling_off);

        // Hand the turn to the running agent, or start one with it. Checked
        // again under the lock: another message may have started it meanwhile.
        let mut live = self.live.lock().expect("live lock");
        let command = Command::Enqueue {
            turn_id: turn_id.clone(),
            prompt,
        };
        // A send to an agent that is gone hands the command back.
        let undelivered = match live.get(id) {
            Some((_, sender)) => sender.send(command).err().map(|e| e.0),
            None => Some(command),
        };
        if let Some(Command::Enqueue { turn_id, prompt }) = undelivered {
            live.remove(id);
            self.start_agent(
                &mut live,
                &session,
                Some(session.provider_session_id.clone()),
                Some((turn_id, prompt)),
            );
        }
        Ok(json!({ "duplicate": false, "turnId": turn_id, "state": "queued" }))
    }

    /// Whether `id` is a bot's own chat.
    pub(crate) async fn is_bot(&self, id: &str) -> Result<bool, ApiError> {
        Ok(is_bot(&self.load(id).await?))
    }

    /// Stops an idle session's agent. The session stays as it is: its next
    /// message starts the agent again, which reopens the conversation. Only
    /// for a session no one else can be sending to.
    pub(crate) fn park(&self, id: &str) {
        // A chat task with no command senders left kills its agent and ends.
        self.live.lock().expect("live lock").remove(id);
    }

    /// Has a running agent started again, between turns, with the session as
    /// it is stored then (its instructions changed). Nothing to do for one
    /// that is not running.
    pub(crate) async fn relaunch(&self, id: &str) -> Result<(), ApiError> {
        self.load(id).await?;
        if let Some(sender) = self.sender(id) {
            let _ = sender.send(Command::Relaunch);
        }
        Ok(())
    }

    /// Refuses a request that ends or files away a bot or its task: they are managed
    /// through `/bots` ([`crate::bots`]).
    async fn refuse_bot(&self, id: &str) -> Result<(), ApiError> {
        let session = self.load(id).await?;
        if is_bot(&session) || is_bot_task(&session) {
            return Err(ApiError::conflict(
                "BOT_SESSION",
                "This is a bot. Manage it under /bots.",
            ));
        }
        Ok(())
    }

    /// Refuses a request that would talk to a bot's background task: its bot
    /// does that.
    async fn refuse_task(&self, id: &str) -> Result<(), ApiError> {
        if is_bot_task(&self.load(id).await?) {
            return Err(ApiError::conflict(
                "BOT_TASK",
                "This is a bot's background task. Talk to the bot instead.",
            ));
        }
        Ok(())
    }

    async fn ask(
        &self,
        id: &str,
        make: impl FnOnce(oneshot::Sender<Result<(), ApiError>>) -> Command,
    ) -> Result<(), ApiError> {
        let session = self.load(id).await?;
        if session.is_terminated {
            return Err(terminated());
        }
        let sender = self.sender(id).ok_or_else(driver_unavailable)?;
        let (reply, answer) = oneshot::channel();
        sender.send(make(reply)).map_err(|_| driver_unavailable())?;
        answer.await.unwrap_or_else(|_| Err(driver_unavailable()))
    }

    pub async fn interrupt(&self, id: &str) -> Result<(), ApiError> {
        self.ask(id, |reply| Command::Interrupt { reply }).await
    }

    pub async fn resolve(
        &self,
        id: &str,
        request_id: &str,
        input: ResolveInput,
    ) -> Result<(), ApiError> {
        let decision = input.decision_id.trim().to_string();
        if decision.is_empty() {
            return Err(ApiError::bad_request(
                "CHAT_DECISION_REQUIRED",
                "decisionId is required",
            ));
        }
        let request_id = request_id.to_string();
        self.ask(id, move |reply| Command::Resolve {
            request_id,
            option_id: decision,
            answers: input.answers,
            reply,
        })
        .await
    }

    // ── Model and permission mode ───────────────────────────────────────────

    /// The settings catalog the `harness` agent reported most recently, in
    /// any chat (empty before one has started). A plain chat's or a bot's has
    /// not every permission mode, so of those only the rest counts.
    async fn agent_catalog(&self, harness: &str) -> Result<Vec<orc_acp::ConfigOption>, ApiError> {
        let harness = harness.to_string();
        let stored = self
            .store
            .read(move |c| sessions::latest_config_options(c, &harness))
            .await
            .map_err(internal)?;
        let Some((stored, coding)) = stored else {
            return Ok(Vec::new());
        };
        let mut catalog = settings::parse_stored(&stored);
        if !coding {
            catalog.retain(|o| o.id != "mode" && o.category.as_deref() != Some("mode"));
        }
        Ok(catalog)
    }

    /// The chat's own catalog, else (not started yet) its agent's latest.
    async fn chat_catalog(
        &self,
        session: &SessionRecord,
    ) -> Result<(Vec<orc_acp::ConfigOption>, bool), ApiError> {
        let own = settings::parse_stored(&session.config_options);
        if !own.is_empty() {
            return Ok((own, true));
        }
        Ok((self.agent_catalog(&session.harness).await?, false))
    }

    /// `GET .../conversation/models`: the models and permission modes the
    /// chat's agent offers, and what the chat uses.
    pub async fn models(&self, id: &str) -> Result<Value, ApiError> {
        let session = self.load(id).await?;
        let (catalog, _) = self.chat_catalog(&session).await?;
        Ok(settings::models_view(
            Harness::of_record(&session.harness),
            &catalog,
            &session.model,
            &session.permission_mode,
        ))
    }

    /// `GET .../conversation/skills`: the slash commands (and skills) the
    /// chat's agent accepts. Its own list once its agent has reported one;
    /// before that, what the same agent last reported (see `commands`).
    /// Always 200: no list is an empty one, so `/` reads as nothing to offer.
    pub async fn skills(&self, id: &str) -> Result<Value, ApiError> {
        let session = self.load(id).await?;
        if has_commands(&session.commands) {
            return Ok(commands::skills_view(
                &commands::parse_stored(&session.commands),
                false,
            ));
        }
        let harness = Harness::of_record(&session.harness).id();
        self.agent_commands(harness, &session.project_id).await
    }

    /// `text` with a leading command spelled as the agent lists it (see
    /// `commands::canonical`), against the chat's own list, else one its
    /// agent reported in the same project; never another project's, whose
    /// project commands may be spelled otherwise.
    async fn canonical_text(
        &self,
        text: String,
        harness: &str,
        project_id: &str,
        own: &str,
    ) -> Result<String, ApiError> {
        if !text.starts_with('/') {
            return Ok(text);
        }
        let stored = if has_commands(own) {
            own.to_string()
        } else {
            let (harness, project) = (harness.to_string(), project_id.to_string());
            self.store
                .read(move |c| sessions::latest_commands(c, &harness, &project))
                .await
                .map_err(internal)?
                .filter(|latest| latest.project_id == project_id)
                .map(|latest| latest.commands)
                .unwrap_or_default()
        };
        Ok(commands::canonical(&text, &commands::parse_stored(&stored)))
    }

    /// `GET /api/v1/agents/{agent}/skills?projectId=`: what a new chat with
    /// `agent` in that project will most likely be offered.
    pub async fn agent_skills(&self, agent: &str, project_id: &str) -> Result<Value, ApiError> {
        Harness::parse(agent).ok_or_else(|| unknown_harness(agent, true))?;
        self.agent_commands(agent, project_id).await
    }

    /// The slash commands `harness` last reported, preferring `project_id`,
    /// as `skills_view`; marked when they come from another project's chat.
    async fn agent_commands(&self, harness: &str, project_id: &str) -> Result<Value, ApiError> {
        let (harness, project) = (harness.to_string(), project_id.to_string());
        let latest = self
            .store
            .read(move |c| sessions::latest_commands(c, &harness, &project))
            .await
            .map_err(internal)?;
        Ok(match latest {
            Some(latest) => commands::skills_view(
                &commands::parse_stored(&latest.commands),
                // Without a project asked about, there is no other one.
                !project_id.is_empty() && latest.project_id != project_id,
            ),
            None => commands::skills_view(&[], false),
        })
    }

    /// `GET /api/v1/agents/{agent}/models`: what a new chat can start with,
    /// from the agent's most recently reported catalog.
    pub async fn agent_models(&self, agent: &str) -> Result<Value, ApiError> {
        let harness = Harness::parse(agent).ok_or_else(|| unknown_harness(agent, true))?;
        let catalog = self.agent_catalog(agent).await?;
        let mut view = settings::models_view(harness, &catalog, "", "");
        view["agentId"] = json!(agent);
        Ok(view)
    }

    /// `PATCH .../conversation/settings`: changes the chat's model and/or
    /// permission mode. A running agent gets them now; otherwise they are
    /// stored and given to the agent when it next starts. A mode that
    /// launches the agent differently (Cursor's and Grok's auto and bypass)
    /// restarts a running agent, which reopens the conversation.
    pub async fn set_settings(&self, id: &str, input: SettingsInput) -> Result<Value, ApiError> {
        let session = self.load(id).await?;
        if session.is_terminated {
            return Err(terminated());
        }
        // What a bot may do is fixed: there is no mode to pick.
        if is_bot(&session) && (input.approval_mode.is_some() || input.plan_mode.is_some()) {
            return Err(ApiError::bad_request(
                "PERMISSION_MODE_NOT_OFFERED",
                "Bots have no permission modes.",
            ));
        }
        let harness = Harness::of_record(&session.harness);
        let (catalog, own) = self.chat_catalog(&session).await?;
        let current_mode = if session.permission_mode.is_empty() && own {
            settings::chat_mode(harness, "", settings::current(&catalog, "mode"))
                .unwrap_or_default()
        } else {
            session.permission_mode.clone()
        };
        let change = settings::resolve(harness, &input, &current_mode, &catalog)?;
        if change.is_empty() {
            return Ok(settings::selected_view(
                harness,
                &session.model,
                &session.permission_mode,
            ));
        }
        let relaunch = change
            .mode
            .as_deref()
            .filter(|m| settings::launch(harness, m) != settings::launch(harness, &current_mode));
        let applied = match self.sender(id) {
            Some(sender) => {
                let (reply, answer) = oneshot::channel();
                let command = match relaunch {
                    Some(mode) => Command::Restart {
                        agent: self.agent_launch(&session, mode),
                        change: change.clone(),
                        reply,
                    },
                    None => Command::Settings {
                        change: change.clone(),
                        reply,
                    },
                };
                let sent = sender.send(command).is_ok();
                match sent {
                    true => match answer.await.unwrap_or_else(|_| Err(driver_unavailable())) {
                        Ok(()) => true,
                        Err(e) if e.code == "CHAT_DRIVER_UNAVAILABLE" => false,
                        Err(e) => return Err(e),
                    },
                    false => false,
                }
            }
            None => false,
        };
        let sid = id.to_string();
        let (session, _) = self
            .store
            .write(move |c| {
                if !applied {
                    sessions::update(
                        c,
                        &sid,
                        &SessionPatch {
                            model: change.model,
                            permission_mode: change.mode,
                            ..Default::default()
                        },
                        Utc::now(),
                    )?;
                }
                let session =
                    sessions::get(c, &sid)?.ok_or_else(|| anyhow::anyhow!("session vanished"))?;
                Ok((session, updated_event(c, &sid)?))
            })
            .await
            .map_err(internal)?;
        Ok(settings::selected_view(
            harness,
            &session.model,
            &session.permission_mode,
        ))
    }

    /// The project's repository, where this chat's worktree is registered.
    async fn project_repo(&self, project_id: &str) -> Result<PathBuf, ApiError> {
        let id = project_id.to_string();
        let project = self
            .store
            .get_project(&id)
            .await
            .map_err(internal)?
            .ok_or_else(|| ApiError::not_found("PROJECT_NOT_FOUND", "Unknown project"))?;
        Ok(PathBuf::from(project.path))
    }

    /// Makes sure the folder the agent will run in is there. Chats from before
    /// worktrees keep using the project folder.
    async fn prepare_workspace(&self, session: &SessionRecord) -> Result<(), ApiError> {
        let path = PathBuf::from(&session.workspace_path);
        if !in_project(session) && !path.as_os_str().is_empty() {
            // One small folder: quick enough to make on the runtime thread.
            return std::fs::create_dir_all(&path).map_err(|err| {
                ApiError::conflict(
                    "CHAT_FOLDER_MISSING",
                    format!("Could not create the chat's folder: {err}"),
                )
            });
        }
        if path.as_os_str().is_empty() {
            return Err(ApiError::conflict(
                "WORKTREE_MISSING",
                "This chat has no worktree.",
            ));
        }
        if !self.worktrees.manages(&path) {
            if projects::is_dir(&path) {
                return Ok(());
            }
            return Err(ApiError::conflict(
                "PROJECT_FOLDER_MISSING",
                "The project's folder is missing.",
            ));
        }
        let repo = self.project_repo(&session.project_id).await?;
        self.worktrees
            .ensure(&repo, &path, &session.branch)
            .await
            .map_err(|err| ApiError::conflict("WORKTREE_MISSING", err))
    }

    /// Removes the chat's worktree once its agent has stopped. A worktree with
    /// uncommitted changes is kept, and so is a branch that has commits.
    /// Removes an ended chat's worktree in the background. A worktree full of
    /// build output can take a long while to delete, and nothing waits on it:
    /// the session event that records the outcome updates the views.
    fn retire_worktree_later(&self, session: SessionRecord) {
        // Stopping: the next daemon's start-up removes it instead.
        if self.stopping() {
            return;
        }
        let Some(me) = self.me.upgrade() else {
            return;
        };
        self.spawn_task(async move { me.retire_worktree(&session).await });
    }

    async fn retire_worktree(&self, session: &SessionRecord) {
        let (attachments, id) = (self.attachments.clone(), session.id.clone());
        let _ = tokio::task::spawn_blocking(move || attachments.remove_session(&id)).await;
        let path = PathBuf::from(&session.workspace_path);
        if is_chat(session) || is_bot(session) {
            return self.retire_chat_folder(session, path).await;
        }
        // It worked in its bot's folder, which stays.
        if is_bot_task(session) {
            return;
        }
        if !self.worktrees.manages(&path) {
            return;
        }
        let Ok(repo) = self.project_repo(&session.project_id).await else {
            tracing::warn!(
                session = %session.id,
                "could not find the project to remove its worktree"
            );
            return;
        };
        let (state, note) = match self
            .worktrees
            .remove(&repo, &path, &session.branch, &session.base_sha)
            .await
        {
            Ok(Removal::KeptDirty) => {
                tracing::info!(
                    session = %session.id,
                    path = %path.display(),
                    "kept the worktree; it has uncommitted changes"
                );
                (workspace::KEPT, workspace::NOTE_UNCOMMITTED.to_string())
            }
            Ok(Removal::Removed { branch_deleted }) => {
                tracing::info!(session = %session.id, branch_deleted, "removed the worktree");
                let note = if branch_deleted {
                    String::new()
                } else {
                    workspace::NOTE_BRANCH_KEPT.to_string()
                };
                (workspace::REMOVED, note)
            }
            Err(err) => {
                tracing::warn!(session = %session.id, error = %err, "could not remove the worktree");
                return;
            }
        };
        let id = session.id.clone();
        if let Err(err) = self
            .store
            .write(move |c| {
                sessions::update(
                    c,
                    &id,
                    &SessionPatch {
                        workspace_state: Some(state.into()),
                        workspace_note: Some(note),
                        ..Default::default()
                    },
                    Utc::now(),
                )?;
                Ok(((), updated_event(c, &id)?))
            })
            .await
        {
            tracing::warn!(
                session = %session.id,
                error = %format!("{err:#}"),
                "could not record what happened to the worktree"
            );
        }
    }
}

impl Sessions {
    /// Removes an ended plain chat's or bot's folder (only ever one under
    /// `<data>/chats` or `<data>/bots`), and records that it is gone.
    async fn retire_chat_folder(&self, session: &SessionRecord, path: PathBuf) {
        let root = if is_bot(session) {
            &self.bots_root
        } else {
            &self.chats_root
        };
        if path.as_os_str().is_empty() || path.parent() != Some(root.as_path()) {
            return;
        }
        let removing = path.clone();
        // On Windows the agent that just stopped can hold its folder (its
        // working directory) for a moment: try again for a few seconds.
        let removed = tokio::task::spawn_blocking(move || {
            let mut attempt = 0;
            loop {
                match std::fs::remove_dir_all(&removing) {
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                    Err(err) if attempt < 25 => {
                        tracing::debug!(error = %err, attempt, "the chat's folder is still in use");
                        attempt += 1;
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                    other => return other,
                }
            }
        })
        .await;
        match removed {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                tracing::warn!(session = %session.id, error = %err, "could not remove the chat's folder");
                return;
            }
            Err(err) => {
                tracing::warn!(session = %session.id, error = %err, "could not remove the chat's folder");
                return;
            }
        }
        let id = session.id.clone();
        if let Err(err) = self
            .store
            .write(move |c| {
                sessions::update(
                    c,
                    &id,
                    &SessionPatch {
                        workspace_state: Some(workspace::REMOVED.into()),
                        ..Default::default()
                    },
                    Utc::now(),
                )?;
                Ok(((), updated_event(c, &id)?))
            })
            .await
        {
            tracing::warn!(
                session = %session.id,
                error = %format!("{err:#}"),
                "could not record that the chat's folder is gone"
            );
        }
    }
}

/// What `kind` asks for a plain chat in a create request.
const KIND_CHAT_INPUT: &str = "chat";

/// The sessions without a project ([`Sessions::open`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Chat,
    Bot,
    BotTask,
}

impl Kind {
    /// Their ids are `<prefix>-<number>`.
    pub(crate) fn prefix(self) -> &'static str {
        match self {
            Kind::Chat => "chat",
            Kind::Bot => "bot",
            Kind::BotTask => "task",
        }
    }

    fn workspace(self) -> &'static str {
        match self {
            Kind::Chat => workspace::KIND_CHAT,
            Kind::Bot => workspace::KIND_BOT,
            Kind::BotTask => workspace::KIND_BOT_TASK,
        }
    }
}

/// What [`Sessions::open`] opens.
pub(crate) struct NewSession {
    pub kind: Kind,
    /// Where it works; a new folder named by its id otherwise.
    pub folder: Option<PathBuf>,
    /// None: the agent names it.
    pub display_name: Option<String>,
    pub harness: Harness,
    pub model: String,
    pub instructions: String,
    pub first: Option<(String, Outgoing)>,
}

/// Whether the session is a plain chat (no project, no coding tools).
pub fn is_chat(s: &SessionRecord) -> bool {
    s.workspace_kind == workspace::KIND_CHAT
}

/// Whether an id is one a bot gets (a project's chat may look the same: ask
/// only of sessions without a project).
pub fn is_bot_id(id: &str) -> bool {
    id.strip_prefix(Kind::Bot.prefix())
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether the session is a bot's own chat.
pub fn is_bot(s: &SessionRecord) -> bool {
    s.workspace_kind == workspace::KIND_BOT
}

/// Whether the session is a bot's background task.
pub fn is_bot_task(s: &SessionRecord) -> bool {
    s.workspace_kind == workspace::KIND_BOT_TASK
}

/// The bot a task works for, whose folder (named by its id) it works in.
fn task_owner(task: &SessionRecord) -> Option<&str> {
    Path::new(&task.workspace_path).file_name()?.to_str()
}

/// Whether the session is a coding chat, in a project.
fn in_project(s: &SessionRecord) -> bool {
    !is_chat(s) && !is_bot(s) && !is_bot_task(s)
}

/// The Rust-only `workspace` object: kind, path, base, state and note.
fn workspace_view(s: &SessionRecord) -> Option<Value> {
    if s.workspace_kind.is_empty() && s.workspace_path.is_empty() {
        return None;
    }
    let kind = if !s.workspace_kind.is_empty() {
        s.workspace_kind.as_str()
    } else {
        workspace::KIND_PROJECT
    };
    let state = if !s.workspace_state.is_empty() {
        s.workspace_state.as_str()
    } else if !s.provision_error.is_empty() {
        "failed"
    } else {
        workspace::READY
    };
    let mut view = json!({ "kind": kind, "state": state });
    if !s.workspace_path.is_empty() {
        view["path"] = json!(s.workspace_path);
    }
    if is_bot_task(s)
        && let Some(bot) = task_owner(s)
    {
        view["botId"] = json!(bot);
    }
    if !s.base_ref.is_empty() || !s.base_sha.is_empty() {
        view["base"] = json!({ "ref": s.base_ref, "sha": s.base_sha });
    }
    if !s.workspace_note.is_empty() {
        view["note"] = json!(s.workspace_note);
    }
    Some(view)
}

/// A new chat's first turn and message; none without text, images or files.
fn first_message(
    prompt: &Option<String>,
    images: Vec<PromptImage>,
    files: Vec<StagedFile>,
) -> Option<(String, Outgoing)> {
    if prompt.is_none() && images.is_empty() && files.is_empty() {
        return None;
    }
    let message = Outgoing {
        text: prompt.clone().unwrap_or_default(),
        images,
        files,
        origin: "human",
        context: None,
    };
    Some((new_id("turn"), message))
}

/// A queued turn and the message that asked for it (the user's, or one
/// `origin` wrote for them), with its images.
/// Returns the message's id.
pub(crate) fn add_user_turn(
    c: &rusqlite::Connection,
    origin: &str,
    session: &str,
    turn: &str,
    text: &str,
    client_message_id: &str,
    images: &[PromptImage],
) -> anyhow::Result<String> {
    let now = Utc::now();
    let message = new_id("msg");
    conversation::insert_turn(c, session, turn, text, now)?;
    let images: Vec<(&str, &str)> = images
        .iter()
        .map(|i| (i.mime_type.as_str(), i.data.as_str()))
        .collect();
    conversation::insert_message(
        c,
        NewMessage {
            id: &message,
            session_id: session,
            turn_id: Some(turn),
            role: "user",
            origin,
            text,
            client_message_id,
            streaming: false,
        },
        now,
    )?;
    conversation::insert_attachments(c, session, &message, &images)?;
    Ok(message)
}

// ── Views (Go shapes) ───────────────────────────────────────────────────────

/// `ControllersSessionView`: every required field, plus what this port knows.
pub fn session_view(s: &SessionRecord) -> Value {
    let (status, display_status) = if s.is_terminated {
        ("terminated", "Terminated")
    } else if s.workspace_state == workspace::PREPARING {
        ("working", workspace::NOTE_PREPARING)
    } else {
        match s.activity_state.as_str() {
            activity::WAITING_INPUT => ("needs_input", "Needs input"),
            activity::ACTIVE | activity::STARTING => ("working", "Working"),
            // Done (its end is scheduled) or archived (the API calls that done): says
            // so once the agent is not busy or asking. Both leave the sidebar.
            _ if s.ends_at.is_some() => ("done", "Done"),
            _ if s.done_at.is_some() => ("done", "Archived"),
            activity::EXITED => ("exited", "Exited"),
            _ => ("idle", "Idle"),
        }
    };
    let activity_state = if s.activity_state == activity::STARTING {
        activity::ACTIVE
    } else {
        s.activity_state.as_str()
    };
    let provision_state = if !s.provision_error.is_empty() {
        "failed"
    } else if s.activity_state == activity::STARTING {
        "provisioning"
    } else {
        "ready"
    };
    let mut view = json!({
        "id": s.id,
        "projectId": s.project_id,
        "kind": "worker",
        "mode": "chat",
        "harness": s.harness,
        "displayName": s.display_name,
        "activity": { "state": activity_state, "lastActivityAt": s.last_activity_at },
        "isTerminated": s.is_terminated,
        "status": status,
        "displayStatus": display_status,
        "kanbanColumn": if s.is_terminated { "archive" } else { "building" },
        "provisionState": provision_state,
        "outputType": "none",
        "prs": [],
        "needsResume": false,
        "autoReviewEnabled": false,
        "terminateOnPrMerge": false,
        "autoInjectReview": false,
        "autoInjectCI": false,
        "isPinned": false,
        "workspacePublished": false,
        "statusReadiness": "ready",
        "chatProviderPreserved": false,
        "createdAt": s.created_at,
        "updatedAt": s.updated_at,
        "lastEventAt": s.updated_at,
    });
    if !s.provision_error.is_empty() {
        view["provisionError"] = json!(s.provision_error);
    }
    if let Some(at) = s.hibernated_at {
        view["hibernatedAt"] = json!(at);
    }
    if let Some(at) = s.ends_at {
        view["endsAt"] = json!(at);
    }
    if let Some(at) = s.done_at {
        view["doneAt"] = json!(at);
    }
    if !s.branch.is_empty() {
        view["branch"] = json!(s.branch);
    }
    if !s.workspace_path.is_empty() {
        view["workspacePath"] = json!(s.workspace_path);
    }
    if !s.base_sha.is_empty() {
        view["diffBaseSha"] = json!(s.base_sha);
    }
    if !s.base_ref.is_empty() {
        view["diffBaseRef"] = json!(s.base_ref);
    }
    if let Some(workspace) = workspace_view(s) {
        view["workspace"] = workspace;
    }
    if !s.last_turn_error.is_empty() {
        view["lastTurnError"] = json!(s.last_turn_error);
    }
    view
}

/// One of a conversation's steps.
pub(crate) fn activity_view(a: &conversation::ActivityRecord) -> Value {
    let mut v = json!({
        "kind": "activity", "id": a.id, "sequence": a.sequence, "revision": a.revision,
        "activityKind": a.activity_kind, "status": a.status, "summary": a.summary,
        "createdAt": a.created_at, "detail": crate::file_diff::without_edit_text(&a.detail),
    });
    if let Some(t) = &a.turn_id {
        v["turnId"] = json!(t);
    }
    if let Some(r) = Some(&a.request_id).filter(|r| !r.is_empty()) {
        v["requestId"] = json!(r);
    }
    if let Some(p) = Some(&a.provider_item_id).filter(|p| !p.is_empty()) {
        v["providerItemId"] = json!(p);
    }
    v
}

/// `ConversationSnapshotResponse`: the whole conversation (no paging yet).
/// `live`: an agent task is running for the chat. Without one, a chat that
/// has not ended is `hibernated` when its conversation can be resumed and
/// `stopped` otherwise; either way a message starts its agent again.
pub fn snapshot_view(s: &SessionRecord, conv: &conversation::Conversation, live: bool) -> Value {
    let controller = if s.is_terminated {
        "stopped"
    } else if !live {
        if s.provider_session_id.is_empty() {
            "stopped"
        } else {
            "hibernated"
        }
    } else if s.activity_state == activity::EXITED {
        "stopped"
    } else if s.activity_state == activity::STARTING {
        "connecting"
    } else if s.activity_state == activity::ACTIVE || s.activity_state == activity::WAITING_INPUT {
        "busy"
    } else {
        "ready"
    };
    let some = |v: &str| (!v.is_empty()).then(|| v.to_string());
    let mut diffs = crate::diff_stats::turn_diffs(&conv.activities);
    let turns: Vec<Value> = conv
        .turns
        .iter()
        .map(|t| {
            let mut v = json!({
                "id": t.id, "state": t.state, "requestedAt": t.requested_at,
                "anchorSequence": t.sequence, "hasHumanPrompt": true,
            });
            if let Some(at) = t.started_at {
                v["startedAt"] = json!(at);
            }
            if let Some(at) = t.completed_at {
                v["completedAt"] = json!(at);
            }
            if let Some(m) = some(&t.error_message) {
                v["errorMessage"] = json!(m);
            }
            if let Some(c) = some(&t.failure_code) {
                v["failureCode"] = json!(c);
            }
            // What the turn's edit tools changed, so far. Absent without an edit.
            if let Some(diff) = diffs.remove(&t.id) {
                v["diff"] = diff;
            }
            v
        })
        .collect();
    let messages: Vec<Value> = conv
        .messages
        .iter()
        .map(|m| {
            let mut v = json!({
                "kind": "message", "id": m.id, "sequence": m.sequence, "revision": m.revision,
                "role": m.role, "origin": m.origin, "text": m.text, "editAvailable": false,
                "streaming": m.streaming, "createdAt": m.created_at, "authoredByUser": m.role == "user" && m.origin == "human",
            });
            if let Some(t) = &m.turn_id { v["turnId"] = json!(t); }
            if let Some(c) = some(&m.client_message_id) { v["clientMessageId"] = json!(c); }
            // Its images, in order; one's data is at `.../messages/{id}/images/{index}`.
            let images: Vec<Value> = conv
                .attachments
                .iter()
                .filter(|a| a.message_id == m.id)
                .map(|a| json!({ "type": "image", "mimeType": a.mime_type }))
                .collect();
            if !images.is_empty() { v["content"] = json!(images); }
            let files: Vec<Value> = conv
                .files
                .iter()
                .filter(|f| f.message_id == m.id)
                .map(|f| json!({ "id": f.id, "name": f.name, "size": f.size }))
                .collect();
            if !files.is_empty() { v["files"] = json!(files); }
            v
        })
        .collect();
    let activities: Vec<Value> = conv.activities.iter().map(activity_view).collect();
    json!({
        "conversationId": s.id,
        "sessionId": s.id,
        "mode": "chat",
        "controller": controller,
        "harness": s.harness,
        "title": s.display_name,
        "latestSequence": s.latest_sequence,
        "hasMoreBefore": false,
        "continueTurnId": "",
        "branchedFromEarlierMessage": false,
        "nativeForkAvailableAfterSequence": 0,
        "turns": turns,
        "messages": messages,
        "activities": activities,
        "settings": settings::selected_view(Harness::of_record(&s.harness), &s.model, &s.permission_mode),
        "usage": usage_view(s),
    })
}

/// `ConversationUsagePayload`: how full the context window is, as the agent
/// last reported (token counts it does not report are 0); null before any.
fn usage_view(s: &SessionRecord) -> Value {
    if s.context_used <= 0 && s.context_window <= 0 {
        return Value::Null;
    }
    json!({
        "contextUsed": s.context_used,
        "contextWindow": s.context_window,
        "inputTokens": 0,
        "outputTokens": 0,
        "cachedTokens": 0,
        "totalTokens": 0,
    })
}

// ── HTTP handlers ───────────────────────────────────────────────────────────

fn parse<T: serde::de::DeserializeOwned + Default>(body: &Bytes) -> Result<T, ApiError> {
    if body.is_empty() {
        return Ok(T::default());
    }
    serde_json::from_slice(body).map_err(|e| ApiError::invalid_json(&e))
}

#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    project: Option<String>,
}

pub async fn create_handler(
    State(s): State<Arc<Sessions>>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (session, prompt_bytes) = s.create(parse(&body)?).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "session": session, "promptBytes": prompt_bytes, "systemPromptBytes": 0 })),
    ))
}

pub async fn list_handler(
    State(s): State<Arc<Sessions>>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "sessions": s.list(q.project).await? })))
}

pub async fn get_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "session": s.get(&id).await? })))
}

pub async fn delete_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    s.refuse_bot(&id).await?;
    s.terminate(&id).await?;
    Ok(Json(json!({ "ok": true, "sessionId": id })))
}

/// `POST /api/v1/sessions/{id}/done`: marks the chat done → `{session}`.
pub async fn mark_done_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    s.refuse_bot(&id).await?;
    Ok(Json(json!({ "session": s.set_done(&id, true).await? })))
}

/// `DELETE /api/v1/sessions/{id}/done`: reopens the chat → `{session}`.
pub async fn reopen_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "session": s.set_done(&id, false).await? })))
}

/// `POST /api/v1/sessions/{id}/finish`: marks the chat done; the daemon ends
/// it after `END_DELAY` → `{session}` (with `endsAt`).
pub async fn finish_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    s.refuse_bot(&id).await?;
    let at = Utc::now() + END_DELAY;
    Ok(Json(
        json!({ "session": s.schedule_end(&id, Some(at)).await? }),
    ))
}

/// `DELETE /api/v1/sessions/{id}/finish`: takes back marking it done → `{session}`.
pub async fn unfinish_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "session": s.schedule_end(&id, None).await? })))
}

pub async fn conversation_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(s.snapshot(&id).await?))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiffQuery {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub turn_id: Option<String>,
}

pub async fn file_diff_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<FileDiffQuery>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(s.file_diff(&id, q).await?))
}

fn commit_not_found() -> ApiError {
    ApiError::not_found(
        "COMMIT_NOT_FOUND",
        "This chat's repository has no such commit.",
    )
}

fn git_failed(err: String) -> ApiError {
    ApiError::internal(
        "GIT_FAILED",
        format!("Git could not read the folder: {err}"),
    )
}

pub async fn workspace_git_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<workspace_git::Overview>, ApiError> {
    Ok(Json(s.workspace_git(&id).await?))
}

#[derive(Debug, Default, Deserialize)]
pub struct WorkspaceFileQuery {
    #[serde(default)]
    pub path: String,
}

pub async fn workspace_git_file_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<WorkspaceFileQuery>,
) -> Result<Json<workspace_git::FileChange>, ApiError> {
    Ok(Json(s.workspace_git_file(&id, &q.path).await?))
}

#[derive(Debug, Default, Deserialize)]
pub struct WorkspaceCommitQuery {
    #[serde(default)]
    pub sha: String,
    /// Only for `.../commit/file`.
    #[serde(default)]
    pub path: String,
}

pub async fn workspace_git_commit_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<WorkspaceCommitQuery>,
) -> Result<Json<workspace_git::CommitDetail>, ApiError> {
    Ok(Json(s.workspace_git_commit(&id, &q.sha).await?))
}

pub async fn workspace_git_commit_file_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<WorkspaceCommitQuery>,
) -> Result<Json<workspace_git::FileChange>, ApiError> {
    Ok(Json(
        s.workspace_git_commit_file(&id, &q.sha, &q.path).await?,
    ))
}

pub async fn send_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    s.refuse_task(&id).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(s.send(&id, parse(&body)?).await?),
    ))
}

pub async fn message_image_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath((id, message, index)): UrlPath<(String, String, i64)>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(s.message_image(&id, &message, index).await?))
}

pub async fn interrupt_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<StatusCode, ApiError> {
    s.refuse_task(&id).await?;
    s.interrupt(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn resolve_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath((id, request_id)): UrlPath<(String, String)>,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    s.resolve(&id, &request_id, parse(&body)?).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn models_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(s.models(&id).await?))
}

pub async fn skills_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(s.skills(&id).await?))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSkillsQuery {
    #[serde(default)]
    pub project_id: String,
}

pub async fn agent_skills_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(agent): UrlPath<String>,
    Query(query): Query<AgentSkillsQuery>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(s.agent_skills(&agent, &query.project_id).await?))
}

pub async fn settings_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    s.refuse_task(&id).await?;
    Ok(Json(s.set_settings(&id, parse(&body)?).await?))
}

pub async fn agent_models_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(agent): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(s.agent_models(&agent).await?))
}

/// `DELETE /api/v1/projects/{id}`: removes the project, then ends its chats.
pub async fn remove_project_handler(
    State(projects): State<Arc<Projects>>,
    State(s): State<Arc<Sessions>>,
    State(schedules): State<Arc<crate::schedules::Schedules>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    projects.remove(&id).await?;
    schedules.delete_project(&id).await;
    s.terminate_project(&id).await;
    Ok(Json(json!({ "projectId": id, "removedStorageDir": false })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use orc_store::sessions::activity;

    fn record() -> SessionRecord {
        let now = Utc::now();
        SessionRecord {
            id: "app-1".into(),
            project_id: "app".into(),
            number: 1,
            display_name: String::new(),
            display_name_explicit: false,
            harness: "claude-code".into(),
            workspace_path: "C:/worktrees/app/app-1".into(),
            branch: String::new(),
            base_ref: String::new(),
            base_sha: String::new(),
            workspace_kind: workspace::KIND_WORKTREE.into(),
            workspace_state: workspace::PREPARING.into(),
            workspace_note: workspace::NOTE_PREPARING.into(),
            activity_state: activity::STARTING.into(),
            is_terminated: false,
            provider_session_id: String::new(),
            provision_error: String::new(),
            last_turn_error: String::new(),
            latest_sequence: 0,
            created_at: now,
            updated_at: now,
            last_activity_at: now,
            hibernated_at: None,
            done_at: None,
            ends_at: None,
            model: String::new(),
            permission_mode: String::new(),
            config_options: String::new(),
            commands: String::new(),
            instructions: String::new(),
            context_used: 0,
            context_window: 0,
        }
    }

    #[test]
    fn the_snapshot_reports_settings_and_usage() {
        let conv = conversation::Conversation::default();
        let mut s = record();
        let view = snapshot_view(&s, &conv, true);
        assert_eq!(view["settings"], json!({}));
        assert_eq!(view["usage"], Value::Null);
        s.model = "opus".into();
        s.permission_mode = "acceptEdits".into();
        s.context_used = 52_000;
        s.context_window = 200_000;
        let view = snapshot_view(&s, &conv, true);
        assert_eq!(
            view["settings"],
            json!({ "model": "opus", "approvalMode": "accept-edits" })
        );
        assert_eq!(view["usage"]["contextUsed"], 52_000);
        assert_eq!(view["usage"]["contextWindow"], 200_000);
    }

    #[test]
    fn preparing_a_worktree_is_reported_on_the_session() {
        let view = session_view(&record());
        assert_eq!(view["displayStatus"], "Preparing the worktree");
        assert_eq!(view["provisionState"], "provisioning");
        assert_eq!(view["workspace"]["kind"], "worktree");
        assert_eq!(view["workspace"]["state"], "preparing");
        assert_eq!(view["workspace"]["note"], "Preparing the worktree");
        assert_eq!(view["workspace"]["path"], "C:/worktrees/app/app-1");
        assert!(view["workspace"].get("base").is_none());
    }

    #[test]
    fn a_kept_or_removed_worktree_keeps_its_result() {
        let mut kept = record();
        kept.workspace_state = workspace::KEPT.into();
        kept.workspace_note = workspace::NOTE_UNCOMMITTED.into();
        kept.is_terminated = true;
        kept.branch = "orchestrator/app-1".into();
        kept.base_ref = "refs/heads/trunk".into();
        kept.base_sha = "abc".into();
        let view = session_view(&kept);
        assert_eq!(view["status"], "terminated");
        assert_eq!(view["workspace"]["state"], "kept");
        assert_eq!(view["workspace"]["note"], "uncommitted changes");
        assert_eq!(
            view["workspace"]["base"],
            json!({ "ref": "refs/heads/trunk", "sha": "abc" })
        );

        let mut removed = kept;
        removed.workspace_state = workspace::REMOVED.into();
        removed.workspace_note = workspace::NOTE_BRANCH_KEPT.into();
        let view = session_view(&removed);
        assert_eq!(view["workspace"]["state"], "removed");
        assert_eq!(view["workspace"]["note"], "The branch was kept");
    }

    #[test]
    fn an_older_chat_reports_the_project_folder() {
        let mut s = record();
        s.workspace_kind.clear();
        s.workspace_state.clear();
        s.workspace_note.clear();
        s.workspace_path = "/repo".into();
        s.activity_state = activity::IDLE.into();
        let view = session_view(&s);
        assert_eq!(view["workspace"]["kind"], "project");
        assert_eq!(view["workspace"]["state"], "ready");
        assert!(view["workspace"].get("note").is_none());
    }

    fn sessions() -> Arc<Sessions> {
        Sessions::new(
            Store::open_in_memory().unwrap(),
            AgentSettings::default(),
            std::env::temp_dir().join("orc-sessions-test-worktrees"),
        )
    }

    #[tokio::test]
    async fn shutdown_stops_chat_tasks_and_waits_for_them() {
        let s = sessions();
        // A chat task: it runs until its command channel closes, then still
        // has work to do (a chat kills its agent) before it ends.
        let (_, mut commands) = {
            let mut live = s.live.lock().unwrap();
            s.register(&mut live, "app-1")
        };
        let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = finished.clone();
        s.spawn_task(async move {
            while commands.recv().await.is_some() {}
            tokio::time::sleep(Duration::from_millis(100)).await;
            flag.store(true, Ordering::SeqCst);
        });

        s.shutdown(Duration::from_secs(5)).await;
        assert!(
            finished.load(Ordering::SeqCst),
            "shutdown returned before the chat task ended"
        );
        assert!(s.live.lock().unwrap().is_empty());
        assert!(s.tasks.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn shutdown_aborts_work_that_outlasts_the_grace() {
        let s = sessions();
        s.spawn_task(std::future::pending());
        tokio::time::timeout(
            Duration::from_secs(5),
            s.shutdown(Duration::from_millis(50)),
        )
        .await
        .expect("shutdown gives up after the grace");
        assert!(s.tasks.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn shutdown_ends_the_end_sweeper() {
        let s = sessions();
        s.spawn_end_sweeper();
        // Ended by the stop signal, not by running out the grace.
        tokio::time::timeout(Duration::from_secs(2), s.shutdown(Duration::from_secs(30)))
            .await
            .expect("the sweeper stops when told");
        assert!(s.tasks.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn no_chat_starts_once_stopping() {
        let s = sessions();
        s.shutdown(Duration::from_secs(1)).await;
        let session = record();
        let (generation, rx) = {
            let mut live = s.live.lock().unwrap();
            s.register(&mut live, &session.id)
        };
        s.spawn_actor(&session, generation, None, None, rx);
        assert!(s.tasks.lock().unwrap().is_empty(), "a chat task started");
        assert!(
            s.live.lock().unwrap().is_empty(),
            "the chat is still registered"
        );
    }
}
