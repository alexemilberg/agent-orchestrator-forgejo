//! Chat sessions and their conversations:
//!
//! - `POST /api/v1/sessions`, `GET /api/v1/sessions[?project=]`
//! - `GET/DELETE /api/v1/sessions/{id}`
//! - `GET /api/v1/sessions/{id}/conversation`
//! - `POST /api/v1/sessions/{id}/conversation/messages`
//! - `POST /api/v1/sessions/{id}/conversation/interrupt`
//! - `POST /api/v1/sessions/{id}/conversation/approvals/{requestId}/resolve`
//!
//! Paths, JSON shapes and error codes follow the Go daemon's OpenAPI spec
//! (`ControllersSessionView`, `ConversationSnapshotResponse`, ...), filled in
//! as far as this port has the facts. Sessions run Claude Code over ACP in
//! the project's folder; one task per session owns its agent ([`crate::chat`]).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use ao_store::conversation::{self, NewMessage};
use ao_store::sessions::{self, SessionPatch, SessionRecord, activity};
use ao_store::{NewEvent, Store};
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::agent::{AgentSettings, HARNESS_CLAUDE_CODE};
use crate::chat::{self, Command, driver_unavailable, new_id, updated_event};
use crate::envelope::ApiError;
use crate::projects::{self, MAX_DISPLAY_NAME_LEN, Projects};

pub struct Sessions {
    store: Store,
    agents: AgentSettings,
    /// Sessions whose agent task is alive.
    /// Each entry carries the generation it was registered with, so an agent
    /// that exits late cannot unregister the one that replaced it.
    live: Mutex<HashMap<String, (u64, mpsc::UnboundedSender<Command>)>>,
    generation: AtomicU64,
    me: Weak<Sessions>,
}

/// `SpawnSessionRequest`, the parts this port uses.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpawnInput {
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
}

/// `SendConversationMessageRequest`, the parts this port uses.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendInput {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub client_message_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveInput {
    #[serde(default)]
    pub decision_id: String,
}

fn not_found() -> ApiError {
    ApiError::not_found("SESSION_NOT_FOUND", "Unknown session")
}

fn terminated() -> ApiError {
    ApiError::conflict("SESSION_TERMINATED", "This chat has ended.")
}

fn internal(e: anyhow::Error) -> ApiError {
    ApiError::internal_cause(
        "SESSION_STORE_FAILED",
        "Failed to read or write the session",
        &e,
    )
}

impl Sessions {
    pub fn new(store: Store, agents: AgentSettings) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            store,
            agents,
            live: Mutex::new(HashMap::new()),
            generation: AtomicU64::new(0),
            me: me.clone(),
        })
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
        Ok(())
    }

    fn sender(&self, id: &str) -> Option<mpsc::UnboundedSender<Command>> {
        self.live
            .lock()
            .expect("live lock")
            .get(id)
            .map(|(_, sender)| sender.clone())
    }

    /// Starts a chat's agent task and registers it. Call with the registry
    /// locked, after checking no agent is registered for the chat.
    fn start_agent(
        &self,
        live: &mut HashMap<String, (u64, mpsc::UnboundedSender<Command>)>,
        session_id: &str,
        workspace: &str,
        resume: Option<String>,
        first_turn: Option<(String, String)>,
    ) {
        let (tx, rx) = mpsc::unbounded_channel();
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        live.insert(session_id.to_string(), (generation, tx));
        let me = self.me.clone();
        let id = session_id.to_string();
        chat::spawn(
            session_id.to_string(),
            self.store.clone(),
            self.agents.claude_launch(Path::new(workspace)),
            resume,
            first_turn,
            rx,
            Box::new(move || {
                if let Some(me) = me.upgrade() {
                    let mut live = me.live.lock().expect("live lock");
                    if live.get(&id).is_some_and(|(g, _)| *g == generation) {
                        live.remove(&id);
                    }
                }
            }),
        );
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
        let project_id = input.project_id.trim().to_string();
        if project_id.is_empty() {
            return Err(ApiError::bad_request(
                "PROJECT_ID_REQUIRED",
                "projectId is required",
            ));
        }
        if let Some(h) = input
            .harness
            .as_deref()
            .map(str::trim)
            .filter(|h| !h.is_empty())
            && h != HARNESS_CLAUDE_CODE
        {
            return Err(ApiError::bad_request(
                "UNKNOWN_HARNESS",
                format!("Only {HARNESS_CLAUDE_CODE} is supported so far."),
            ));
        }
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
        let prompt = input.prompt.filter(|p| !p.trim().is_empty());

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
        let workspace = project.path.clone();
        let first_turn = prompt.as_ref().map(|p| (new_id("turn"), p.clone()));
        let turn_for_write = first_turn.clone();
        let explicit = display_name.is_some();
        let name = display_name.unwrap_or_default();
        let project_for_write = project_id.clone();
        let (session, _) = self
            .store
            .write(move |c| {
                let now = Utc::now();
                let number = sessions::next_number(c, &project_for_write)?;
                let record = SessionRecord {
                    id: format!("{prefix}-{number}"),
                    project_id: project_for_write.clone(),
                    number,
                    display_name: name,
                    display_name_explicit: explicit,
                    harness: HARNESS_CLAUDE_CODE.into(),
                    workspace_path: workspace,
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
                };
                sessions::insert(c, &record)?;
                if let Some((turn, prompt)) = &turn_for_write {
                    add_user_turn(c, &record.id, turn, prompt, "")?;
                }
                let created = NewEvent {
                    project_id: project_for_write,
                    session_id: Some(record.id.clone()),
                    event_type: "session_created",
                    payload: json!({ "id": record.id, "sessionId": record.id, "projectId": record.project_id }),
                };
                let session = sessions::get(c, &record.id)?.expect("just inserted");
                Ok((session, vec![created]))
            })
            .await
            .map_err(internal)?;

        {
            let mut live = self.live.lock().expect("live lock");
            self.start_agent(&mut live, &session.id, &project.path, None, first_turn);
        }
        let prompt_bytes = prompt.map(|p| p.len()).unwrap_or(0);
        Ok((session_view(&session), prompt_bytes))
    }

    pub async fn list(&self, project: Option<String>) -> Result<Vec<Value>, ApiError> {
        let rows = self
            .store
            .read(move |c| sessions::list(c, project.as_deref().filter(|p| !p.is_empty())))
            .await
            .map_err(internal)?;
        Ok(rows.iter().map(session_view).collect())
    }

    pub async fn get(&self, id: &str) -> Result<Value, ApiError> {
        Ok(session_view(&self.load(id).await?))
    }

    /// Ends a chat: stops its agent, cancels what is open, marks it terminated.
    pub async fn terminate(&self, id: &str) -> Result<(), ApiError> {
        let session = self.load(id).await?;
        if let Some(sender) = self.sender(id) {
            let (reply, done) = oneshot::channel();
            if sender.send(Command::Terminate { reply }).is_ok() {
                let _ = done.await;
                return Ok(());
            }
        }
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
        Ok(())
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

    pub async fn send(&self, id: &str, input: SendInput) -> Result<Value, ApiError> {
        if input.text.trim().is_empty() {
            return Err(ApiError::bad_request(
                "CHAT_MESSAGE_EMPTY",
                "The message is empty.",
            ));
        }
        let session = self.load(id).await?;
        if session.is_terminated {
            return Err(terminated());
        }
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
        // A chat whose agent is not running (the daemon restarted, the agent
        // crashed or never started) is started again by the message, resuming
        // its conversation where the agent still has it.
        let restart = self.sender(id).is_none();
        let turn_id = new_id("turn");
        let (sid, turn, text, cid) = (
            id.to_string(),
            turn_id.clone(),
            input.text.clone(),
            client_id,
        );
        self.store
            .write(move |c| {
                add_user_turn(c, &sid, &turn, &text, &cid)?;
                if restart {
                    sessions::update(
                        c,
                        &sid,
                        &SessionPatch {
                            activity_state: Some(activity::STARTING.into()),
                            ..Default::default()
                        },
                        Utc::now(),
                    )?;
                }
                Ok(((), updated_event(c, &sid)?))
            })
            .await
            .map_err(internal)?;

        // Hand the turn to the running agent, or start one with it. Checked
        // again under the lock: another message may have started it meanwhile.
        let mut live = self.live.lock().expect("live lock");
        let running = live.get(id).map(|(_, sender)| sender.clone());
        let delivered = running.is_some_and(|sender| {
            sender
                .send(Command::Enqueue {
                    turn_id: turn_id.clone(),
                    prompt: input.text.clone(),
                })
                .is_ok()
        });
        if !delivered {
            live.remove(id);
            self.start_agent(
                &mut live,
                id,
                &session.workspace_path,
                Some(session.provider_session_id.clone()),
                Some((turn_id.clone(), input.text)),
            );
        }
        Ok(json!({ "duplicate": false, "turnId": turn_id, "state": "queued" }))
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
            reply,
        })
        .await
    }
}

/// A queued turn and the user's message that asked for it.
fn add_user_turn(
    c: &rusqlite::Connection,
    session: &str,
    turn: &str,
    text: &str,
    client_message_id: &str,
) -> anyhow::Result<()> {
    let now = Utc::now();
    conversation::insert_turn(c, session, turn, text, now)?;
    conversation::insert_message(
        c,
        NewMessage {
            id: &new_id("msg"),
            session_id: session,
            turn_id: Some(turn),
            role: "user",
            origin: "human",
            text,
            client_message_id,
            streaming: false,
        },
        now,
    )?;
    Ok(())
}

// ── Views (Go shapes) ───────────────────────────────────────────────────────

/// `ControllersSessionView`: every required field, plus what this port knows.
pub fn session_view(s: &SessionRecord) -> Value {
    let (status, display_status) = if s.is_terminated {
        ("terminated", "Terminated")
    } else {
        match s.activity_state.as_str() {
            activity::WAITING_INPUT => ("needs_input", "Needs input"),
            activity::ACTIVE | activity::STARTING => ("working", "Working"),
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
    if !s.last_turn_error.is_empty() {
        view["lastTurnError"] = json!(s.last_turn_error);
    }
    view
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
                "streaming": m.streaming, "createdAt": m.created_at, "authoredByUser": m.role == "user",
            });
            if let Some(t) = &m.turn_id { v["turnId"] = json!(t); }
            if let Some(c) = some(&m.client_message_id) { v["clientMessageId"] = json!(c); }
            v
        })
        .collect();
    let activities: Vec<Value> = conv
        .activities
        .iter()
        .map(|a| {
            let mut v = json!({
                "kind": "activity", "id": a.id, "sequence": a.sequence, "revision": a.revision,
                "activityKind": a.activity_kind, "status": a.status, "summary": a.summary,
                "createdAt": a.created_at, "detail": a.detail,
            });
            if let Some(t) = &a.turn_id {
                v["turnId"] = json!(t);
            }
            if let Some(r) = some(&a.request_id) {
                v["requestId"] = json!(r);
            }
            if let Some(p) = some(&a.provider_item_id) {
                v["providerItemId"] = json!(p);
            }
            v
        })
        .collect();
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
        "settings": {},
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
    s.terminate(&id).await?;
    Ok(Json(json!({ "ok": true, "sessionId": id })))
}

pub async fn conversation_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(s.snapshot(&id).await?))
}

pub async fn send_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    Ok((
        StatusCode::ACCEPTED,
        Json(s.send(&id, parse(&body)?).await?),
    ))
}

pub async fn interrupt_handler(
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<StatusCode, ApiError> {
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

/// `DELETE /api/v1/projects/{id}`: removes the project, then ends its chats.
pub async fn remove_project_handler(
    State(projects): State<Arc<Projects>>,
    State(s): State<Arc<Sessions>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    projects.remove(&id).await?;
    s.terminate_project(&id).await;
    Ok(Json(json!({ "projectId": id, "removedStorageDir": false })))
}
