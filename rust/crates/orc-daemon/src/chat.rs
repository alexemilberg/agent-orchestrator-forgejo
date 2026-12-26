//! One chat session's agent: a task that owns the ACP process, runs queued
//! turns one at a time, and records what the agent does.
//!
//! Mapping from ACP to the stored conversation (Go shapes):
//!
//! - `agent_message_chunk` → an assistant message, streaming until the turn
//!   ends; anything else in between starts a new message.
//! - `agent_thought_chunk` → a `reasoning` activity ("Thinking").
//! - `tool_call` / `tool_call_update` → an activity by tool kind: `execute`
//!   is `command`, `edit`/`delete`/`move` are `file_change`, `think` is
//!   `reasoning`, everything else `mcp_tool` (as the Go driver).
//! - `plan` → one `plan` activity per turn, updated in place.
//! - `session_info_update` → the session's name, unless the user named it.
//! - `session/request_permission` → a pending `approval` activity; the
//!   session waits for input until the user picks one of the offered options.
//! - `config_option_update` / `current_mode_update` → the chat's settings
//!   catalog, model and permission mode (see `settings`).
//! - `usage_update` → how full the context window is.
//!
//! When the agent starts (new or reopened) it gets the chat's model and
//! permission mode, if they differ from its own and it offers them.
//!
//! Every change is written with a `session_updated` event (the Go payload:
//! `id`, `sessionId`, `conversationId`, `activity`, `isTerminated`).
//! Streamed text is written as it arrives but announced at most every 100 ms.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use chrono::Utc;
use orc_acp::{
    AcpError, AgentProcess, Client, ConfigOption, Incoming, LaunchSpec, McpServer,
    PermissionOutcome, PermissionResponder, Prompt, SessionUpdate, StopReason, ToolCall,
    ToolCallUpdate,
};
use orc_store::bots;
use orc_store::conversation::{self, ActivityPatch, NewActivity, NewMessage};
use orc_store::sessions::{self, SessionPatch, activity};
use orc_store::{NewEvent, Store};
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::{commands, diff_stats, file_diff, plugins};
use tokio::task::{JoinError, JoinHandle};

use crate::agent::Harness;
use crate::envelope::ApiError;
use crate::settings::{self, Answers, Change};

const FLUSH_INTERVAL: Duration = Duration::from_millis(100);

pub enum Command {
    Enqueue {
        turn_id: String,
        prompt: Prompt,
    },
    Interrupt {
        reply: oneshot::Sender<Result<(), ApiError>>,
    },
    Resolve {
        request_id: String,
        option_id: String,
        /// The answers to a question request (question text → answer).
        answers: Option<Value>,
        reply: oneshot::Sender<Result<(), ApiError>>,
    },
    /// Changes the model and/or permission mode now (the running turn may
    /// already use the new mode; the model applies from the next request).
    Settings {
        change: Change,
        reply: oneshot::Sender<Result<(), ApiError>>,
    },
    /// Restarts the agent with `agent` (another launch for a changed
    /// permission mode) after storing `change`, and reopens the conversation.
    /// Refused while a turn runs or waits.
    Restart {
        agent: AgentLaunch,
        change: Change,
        reply: oneshot::Sender<Result<(), ApiError>>,
    },
    /// Restarts the agent as soon as no turn runs, before what waits, and
    /// reopens the conversation. It is launched as the session is then: what
    /// a bot is told can change until the turn's end.
    Relaunch,
    Terminate {
        reply: oneshot::Sender<()>,
    },
}

/// A session's `session_updated` event, built from its current row.
pub fn updated_event(conn: &Connection, session_id: &str) -> anyhow::Result<Vec<NewEvent>> {
    Ok(sessions::get(conn, session_id)?
        .map(|s| NewEvent {
            project_id: s.project_id.clone(),
            session_id: Some(s.id.clone()),
            event_type: "session_updated",
            payload: json!({
                "id": s.id,
                "sessionId": s.id,
                "conversationId": s.id,
                "activity": s.activity_state,
                "isTerminated": s.is_terminated,
            }),
        })
        .into_iter()
        .collect())
}

pub fn new_id(prefix: &str) -> String {
    format!("{prefix}-{}", uuid::Uuid::new_v4().simple())
}

pub fn driver_unavailable() -> ApiError {
    ApiError::conflict(
        "CHAT_DRIVER_UNAVAILABLE",
        "This chat's agent is not running. Send a message to start it again.",
    )
}

/// The chat's agent and how to start it (or why it cannot be).
pub struct AgentLaunch {
    pub harness: Harness,
    pub spec: Result<LaunchSpec, String>,
    /// Sent as `_meta` when opening or reopening the session.
    pub session_meta: Option<Value>,
    /// Tool servers the agent starts for the session.
    pub mcp_servers: Vec<McpServer>,
}

/// How the agent is launched as its session is stored now; `None` if that
/// cannot be read.
pub type Renew =
    Box<dyn Fn() -> Pin<Box<dyn Future<Output = Option<AgentLaunch>> + Send>> + Send + Sync>;

/// How the chat's agent is started, now and when it is started anew.
pub struct Launch {
    pub first: AgentLaunch,
    pub renew: Renew,
}

/// The chat's task, for the caller to spawn. With `resume`, the agent reopens
/// that earlier conversation (its provider session id) instead of starting a
/// new one. `on_exit` runs once the agent is gone; afterwards the task answers
/// any remaining commands as a session without an agent. Once every sender of
/// `commands` is dropped, the task kills the agent and ends without recording
/// anything, as if the daemon had exited.
pub fn task(
    session_id: String,
    store: Store,
    agent: Launch,
    resume: Option<String>,
    first_turn: Option<(String, Prompt)>,
    commands: mpsc::UnboundedReceiver<Command>,
    on_exit: Box<dyn FnOnce() + Send>,
) -> impl Future<Output = ()> + Send + 'static {
    let AgentLaunch {
        harness,
        spec: launch,
        session_meta,
        mcp_servers,
    } = agent.first;
    let renew = agent.renew;
    let actor = Actor {
        session_id,
        store,
        harness,
        session_meta,
        mcp_servers,
        mode: String::new(),
        queue: first_turn.into_iter().collect(),
        resume: resume.filter(|id| !id.is_empty()),
        client: None,
        provider_session: String::new(),
        running: None,
        approvals: HashMap::new(),
        catalog: Vec::new(),
        renew,
        relaunch: false,
        dirty: false,
    };
    actor.run(launch, commands, on_exit)
}

struct Running {
    turn_id: String,
    message_id: Option<String>,
    thought_id: Option<String>,
    plan_id: Option<String>,
    handle: JoinHandle<Result<StopReason, AcpError>>,
}

struct Approval {
    activity_id: String,
    turn_id: Option<String>,
    /// The offered options' ids and kinds (`allow_once`, `reject_once`, ...).
    options: Vec<(String, String)>,
    /// Set when the agent asks the user questions (Claude Code's
    /// `AskUserQuestion`): an `allow` choice then needs answers.
    questions: Option<Value>,
    /// A bot's plugin tool: "always" is remembered for the bot.
    tool: Option<String>,
    responder: PermissionResponder,
}

struct Actor {
    session_id: String,
    store: Store,
    harness: Harness,
    /// `_meta` for opening and reopening the session.
    session_meta: Option<Value>,
    mcp_servers: Vec<McpServer>,
    /// The chat's permission mode, for agents whose modes are the daemon's
    /// (see `settings`); others keep theirs in the catalog.
    mode: String,
    queue: VecDeque<(String, Prompt)>,
    /// The earlier conversation to reopen when the agent starts.
    resume: Option<String>,
    client: Option<Client>,
    provider_session: String,
    running: Option<Running>,
    approvals: HashMap<String, Approval>,
    /// The agent's settings catalog, as it last reported it.
    catalog: Vec<ConfigOption>,
    renew: Renew,
    /// Launch the agent anew once the running turn has ended.
    relaunch: bool,
    /// Written but not yet announced.
    dirty: bool,
}

enum Next {
    Command(Option<Command>),
    Agent(Option<Incoming>),
    TurnDone(Result<Result<StopReason, AcpError>, JoinError>),
    Flush,
}

async fn turn_done(
    running: &mut Option<Running>,
) -> Result<Result<StopReason, AcpError>, JoinError> {
    match running {
        Some(r) => (&mut r.handle).await,
        None => std::future::pending().await,
    }
}

fn tool_activity_kind(kind: Option<&str>) -> &'static str {
    match kind {
        Some("execute") => "command",
        Some("edit" | "delete" | "move") => "file_change",
        Some("think") => "reasoning",
        _ => "mcp_tool",
    }
}

fn tool_status(status: Option<&str>) -> &'static str {
    match status {
        Some("completed") => "completed",
        Some("failed") => "failed",
        _ => "running",
    }
}

fn tool_detail(call: &ToolCall) -> Value {
    let mut detail = json!({
        "toolCallId": call.tool_call_id,
        "toolKind": call.kind,
        "rawInput": call.raw_input,
        "text": call.text,
        "locations": call.locations,
    });
    if !call.diffs.is_empty() {
        detail["diff"] = diff_stats::tool_files_value(&call.diffs);
        detail["edits"] = file_diff::tool_edits_value(&call.diffs);
    }
    detail
}

impl Actor {
    async fn run(
        mut self,
        launch: Result<LaunchSpec, String>,
        mut commands: mpsc::UnboundedReceiver<Command>,
        on_exit: Box<dyn FnOnce() + Send>,
    ) {
        match self.start(launch).await {
            Ok(mut process) => self.serve(&mut process, &mut commands).await,
            Err(message) => self.fail_start(&message).await,
        }
        on_exit();
        while let Some(command) = commands.recv().await {
            self.dead_command(command).await;
        }
    }

    // ── Lifecycle ───────────────────────────────────────────────────────────

    async fn start(&mut self, launch: Result<LaunchSpec, String>) -> Result<AgentProcess, String> {
        let spec = launch?;
        let mut process = orc_acp::spawn(&spec)
            .map_err(|e| format!("Could not start {}: {e}", spec.program.display()))?;
        let stderr = process.stderr_handle();
        let explain = |e: AcpError| {
            let tail = stderr();
            if tail.is_empty() {
                e.to_string()
            } else {
                format!("{e}\n{tail}")
            }
        };
        let caps = process
            .client
            .initialize("orcd", crate::VERSION)
            .await
            .map_err(|e| format!("The agent did not start: {}", explain(e)))?;

        // Reopen the earlier conversation when there is one. The daemon keeps
        // its own history, so `session/resume` (no replay) is preferred; with
        // `session/load` the replayed updates are dropped below.
        let mut meta = self.session_meta.clone();
        if let Some(orc) = meta.as_mut().map(|m| &mut m["orc"])
            && orc["profile"] == "bot"
            && orc["guardPages"] == true
            && self.resume.is_some()
        {
            orc["given"] = json!(self.given_addresses().await);
        }
        let meta = meta.as_ref();
        let servers = self.mcp_servers.clone();
        let mut lost = false;
        let reopened = match self.resume.take() {
            Some(earlier) if caps.resume_session || caps.load_session => {
                let reopen = if caps.resume_session {
                    process
                        .client
                        .resume_session(&earlier, &spec.cwd, &servers, meta)
                        .await
                } else {
                    process
                        .client
                        .load_session(&earlier, &spec.cwd, &servers, meta)
                        .await
                };
                // Everything the agent sent before answering is history we have.
                while let Ok(incoming) = process.events.try_recv() {
                    if let Incoming::Closed { reason } = incoming {
                        return Err(format!(
                            "The agent stopped while reopening the chat: {reason}"
                        ));
                    }
                }
                match reopen {
                    Ok(catalog) => Some((earlier, catalog)),
                    Err(e) if e.is_resource_not_found() => {
                        lost = true;
                        None
                    }
                    Err(e) => {
                        return Err(format!(
                            "The agent could not reopen this chat: {}",
                            explain(e)
                        ));
                    }
                }
            }
            Some(_) => {
                lost = true;
                None
            }
            None => None,
        };
        let (provider_session, catalog) = match reopened {
            Some(reopened) => reopened,
            None => {
                let opened = process
                    .client
                    .new_session(&spec.cwd, &servers, meta)
                    .await
                    .map_err(|e| format!("The agent could not open a session: {}", explain(e)))?;
                (opened.session_id, opened.config_options)
            }
        };

        self.client = Some(process.client.clone());
        self.provider_session = provider_session.clone();
        self.catalog = catalog;
        self.apply_stored_settings().await;
        let (stored, model, mode) = self.settings_row();
        let id = self.session_id.clone();
        let queued: Vec<String> = self.queue.iter().map(|(turn, _)| turn.clone()).collect();
        self.commit(move |c| {
            let now = Utc::now();
            // Only worth saying when there was something to forget: a chat
            // reopened before its first turn (Cursor keeps no such session) is not.
            let had_turns = lost
                && conversation::load(c, &id)?
                    .turns
                    .iter()
                    .any(|t| !queued.contains(&t.id));
            if had_turns {
                // Say so in the conversation: the agent will not remember what came before.
                conversation::insert_activity(
                    c,
                    NewActivity {
                        id: &new_id("act"),
                        session_id: &id,
                        turn_id: None,
                        activity_kind: "system",
                        status: "completed",
                        summary: "The agent no longer had this conversation, so it continues without the earlier messages.",
                        detail: &json!({ "reason": "conversation_not_found" }),
                        request_id: "",
                        provider_item_id: "",
                    },
                    now,
                )?;
            }
            sessions::update(
                c,
                &id,
                &SessionPatch {
                    provider_session_id: Some(provider_session),
                    activity_state: Some(activity::IDLE.into()),
                    provision_error: Some(String::new()),
                    hibernated: Some(false),
                    config_options: stored,
                    model,
                    permission_mode: mode,
                    ..Default::default()
                },
                now,
            )
            .map(|_| ())
        })
        .await;
        Ok(process)
    }

    async fn serve(
        &mut self,
        process: &mut AgentProcess,
        commands: &mut mpsc::UnboundedReceiver<Command>,
    ) {
        let mut stderr = process.stderr_handle();
        let mut flush = tokio::time::interval(FLUSH_INTERVAL);
        flush.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            if self.running.is_none()
                && std::mem::take(&mut self.relaunch)
                && let Some(agent) = (self.renew)().await
            {
                if let Err(message) = self.restart(process, agent, Change::default()).await {
                    self.fail_start(&message).await;
                    return;
                }
                stderr = process.stderr_handle();
            }
            self.start_next_turn().await;
            // Biased. Commands come first: each stored update is a write, so
            // a fast agent on a slow disk can run ahead of this loop, and a
            // stop behind that backlog would wait until the turn had ended
            // and then find nothing to stop. The agent's updates come before
            // the turn's end: a turn's last updates are queued before its
            // prompt answer resolves, and finishing the turn first would drop
            // them as updates for no turn.
            let next = tokio::select! {
                biased;
                command = commands.recv() => Next::Command(command),
                incoming = process.events.recv() => Next::Agent(incoming),
                result = turn_done(&mut self.running) => Next::TurnDone(result),
                _ = flush.tick() => Next::Flush,
            };
            match next {
                Next::Command(Some(Command::Terminate { reply })) => {
                    process.kill().await;
                    self.terminate().await;
                    let _ = reply.send(());
                    return;
                }
                Next::Command(Some(Command::Restart {
                    agent,
                    change,
                    reply,
                })) => {
                    if self.running.is_some() || !self.queue.is_empty() {
                        let _ = reply.send(Err(ApiError::conflict(
                            "CHAT_BUSY",
                            "This change restarts the agent. Wait for the running turn to finish, or stop it, and try again.",
                        )));
                        continue;
                    }
                    match self.restart(process, agent, change).await {
                        Ok(()) => {
                            stderr = process.stderr_handle();
                            let _ = reply.send(Ok(()));
                        }
                        Err(message) => {
                            let _ = reply.send(Err(ApiError::conflict(
                                "CHAT_RESTART_FAILED",
                                message.clone(),
                            )));
                            self.fail_start(&message).await;
                            return;
                        }
                    }
                }
                Next::Command(Some(Command::Relaunch)) => self.relaunch = true,
                Next::Command(Some(command)) => self.command(command).await,
                Next::Command(None) => {
                    process.kill().await;
                    return;
                }
                Next::Agent(Some(Incoming::Closed { reason })) => {
                    self.agent_gone(&reason, &stderr()).await;
                    return;
                }
                Next::Agent(None) => {
                    self.agent_gone("the agent connection ended", &stderr())
                        .await;
                    return;
                }
                Next::Agent(Some(incoming)) => self.incoming(incoming).await,
                Next::TurnDone(result) => {
                    // Belt and braces: apply anything already queued first.
                    while let Ok(incoming) = process.events.try_recv() {
                        if let Incoming::Closed { reason } = incoming {
                            self.agent_gone(&reason, &stderr()).await;
                            return;
                        }
                        self.incoming(incoming).await;
                    }
                    self.turn_finished(result).await;
                }
                Next::Flush => {
                    if self.dirty {
                        self.announce().await;
                    }
                }
            }
        }
    }

    /// Replaces an idle agent with one launched by `agent`: stores `change`
    /// (the new agent gets it as it starts), stops the old process, and
    /// reopens the conversation in the new one.
    async fn restart(
        &mut self,
        process: &mut AgentProcess,
        agent: AgentLaunch,
        change: Change,
    ) -> Result<(), String> {
        let id = self.session_id.clone();
        self.commit(move |c| {
            sessions::update(
                c,
                &id,
                &SessionPatch {
                    model: change.model,
                    permission_mode: change.mode,
                    activity_state: Some(activity::STARTING.into()),
                    ..Default::default()
                },
                Utc::now(),
            )
            .map(|_| ())
        })
        .await;
        process.kill().await;
        self.client = None;
        self.resume = Some(std::mem::take(&mut self.provider_session)).filter(|s| !s.is_empty());
        self.session_meta = agent.session_meta;
        self.mcp_servers = agent.mcp_servers;
        *process = self.start(agent.spec).await?;
        Ok(())
    }

    /// The agent never became ready: fail what was queued and say why.
    async fn fail_start(&mut self, message: &str) {
        tracing::warn!(session = %self.session_id, error = %message, "chat agent did not start");
        let id = self.session_id.clone();
        let message = message.to_string();
        let queued: Vec<String> = self.queue.drain(..).map(|(turn, _)| turn).collect();
        self.commit(move |c| {
            let now = Utc::now();
            for turn in &queued {
                conversation::finish_turn(c, turn, "failed", &message, "AGENT_START_FAILED", now)?;
            }
            sessions::update(
                c,
                &id,
                &SessionPatch {
                    activity_state: Some(activity::EXITED.into()),
                    provision_error: Some(message),
                    ..Default::default()
                },
                now,
            )?;
            Ok(())
        })
        .await;
    }

    /// The agent process ended on its own.
    async fn agent_gone(&mut self, reason: &str, stderr: &str) {
        let mut message = format!("The agent stopped: {reason}.");
        if !stderr.is_empty() {
            message.push('\n');
            message.push_str(stderr);
        }
        tracing::warn!(session = %self.session_id, error = %message, "chat agent exited");
        self.end_everything("failed", &message, "AGENT_EXITED", false)
            .await;
    }

    /// DELETE: the agent is already killed.
    async fn terminate(&mut self) {
        self.end_everything("cancelled", "The chat was ended.", "", true)
            .await;
    }

    async fn end_everything(
        &mut self,
        state: &'static str,
        message: &str,
        code: &'static str,
        terminated: bool,
    ) {
        for (_, approval) in self.approvals.drain() {
            approval.responder.respond(PermissionOutcome::Cancelled);
        }
        let running = self.running.take().map(|r| {
            r.handle.abort();
            r.turn_id
        });
        let queued: Vec<String> = self.queue.drain(..).map(|(turn, _)| turn).collect();
        let id = self.session_id.clone();
        let message = message.to_string();
        self.commit(move |c| {
            let now = Utc::now();
            for turn in running.iter().chain(queued.iter()) {
                conversation::finish_streaming(c, turn, now)?;
                conversation::close_open_activities(c, turn, "cancelled", now)?;
                conversation::finish_turn(c, turn, state, &message, code, now)?;
            }
            sessions::update(
                c,
                &id,
                &SessionPatch {
                    activity_state: Some(activity::EXITED.into()),
                    is_terminated: terminated.then_some(true),
                    last_turn_error: (!terminated).then(|| message.clone()),
                    ..Default::default()
                },
                now,
            )?;
            Ok(())
        })
        .await;
    }

    async fn dead_command(&mut self, command: Command) {
        match command {
            Command::Enqueue { turn_id, .. } => {
                self.commit(move |c| {
                    conversation::finish_turn(
                        c,
                        &turn_id,
                        "failed",
                        "This chat's agent is not running.",
                        "CHAT_DRIVER_UNAVAILABLE",
                        Utc::now(),
                    )
                })
                .await;
            }
            Command::Interrupt { reply } => {
                let _ = reply.send(Err(driver_unavailable()));
            }
            Command::Resolve { reply, .. }
            | Command::Settings { reply, .. }
            | Command::Restart { reply, .. } => {
                let _ = reply.send(Err(driver_unavailable()));
            }
            // The next message starts it anew anyway.
            Command::Relaunch => {}
            Command::Terminate { reply } => {
                let id = self.session_id.clone();
                self.commit(move |c| {
                    sessions::update(
                        c,
                        &id,
                        &SessionPatch {
                            is_terminated: Some(true),
                            activity_state: Some(activity::EXITED.into()),
                            ..Default::default()
                        },
                        Utc::now(),
                    )
                    .map(|_| ())
                })
                .await;
                let _ = reply.send(());
            }
        }
    }

    // ── Settings ────────────────────────────────────────────────────────────

    /// The chat's permission mode as the agent last reported it (see
    /// `settings::chat_mode`). `None`: nothing to record.
    fn chat_mode(&self) -> Option<String> {
        settings::chat_mode(
            self.harness,
            &self.mode,
            settings::current(&self.catalog, "mode"),
        )
    }

    /// The catalog, model and mode to store, from what the agent reported.
    /// Without a catalog the stored (wanted) values stay as they are.
    fn settings_row(&self) -> (Option<String>, Option<String>, Option<String>) {
        if self.catalog.is_empty() {
            return (None, None, None);
        }
        (
            Some(settings::to_stored(&self.catalog)),
            settings::current(&self.catalog, "model").map(str::to_string),
            self.chat_mode(),
        )
    }

    async fn save_settings(&mut self) {
        let (stored, model, mode) = self.settings_row();
        if let Some(mode) = &mode {
            self.mode = mode.clone();
        }
        let id = self.session_id.clone();
        self.commit(move |c| {
            sessions::update(
                c,
                &id,
                &SessionPatch {
                    config_options: stored,
                    model,
                    permission_mode: mode,
                    ..Default::default()
                },
                Utc::now(),
            )
            .map(|_| ())
        })
        .await;
    }

    /// The addresses the user wrote in this chat, for an agent that reopens it.
    async fn given_addresses(&self) -> String {
        let id = self.session_id.clone();
        let read = self.store.read(move |c| conversation::said_by_user(c, &id));
        match read.await {
            Ok(texts) => addresses(&texts),
            Err(err) => {
                tracing::warn!(error = %format!("{err:#}"), "could not read what the user wrote");
                String::new()
            }
        }
    }

    /// Gives a freshly opened agent the chat's model and mode, where they
    /// differ from its own and it offers them. A value it does not offer is
    /// dropped: the chat then shows what the agent actually runs.
    async fn apply_stored_settings(&mut self) {
        let id = self.session_id.clone();
        let (model, mode) = match self
            .store
            .read(move |c| Ok(sessions::get(c, &id)?.map(|s| (s.model, s.permission_mode))))
            .await
        {
            Ok(Some(wanted)) => wanted,
            Ok(None) => return,
            Err(err) => {
                tracing::warn!(session = %self.session_id, error = %format!("{err:#}"), "could not read the chat's settings");
                return;
            }
        };
        let agent_mode = settings::agent_mode(self.harness, &mode)
            .unwrap_or_default()
            .to_string();
        self.mode = mode;
        for (kind, value) in [("model", model), ("mode", agent_mode)] {
            if value.is_empty()
                || settings::current(&self.catalog, kind) == Some(value.as_str())
                || !settings::offers(&self.catalog, kind, &value)
            {
                continue;
            }
            if let Err(err) = self.set_option(kind, &value).await {
                tracing::warn!(session = %self.session_id, setting = kind, %value, error = %err, "the agent did not take the chat's setting");
            }
        }
    }

    /// Sets the agent's `kind` option (`model` or `mode`) and records the
    /// catalog it answers. `Ok(false)` when the agent has no such option.
    async fn set_option(&mut self, kind: &str, value: &str) -> Result<bool, AcpError> {
        let Some(option_id) = settings::find(&self.catalog, kind).map(|o| o.id.clone()) else {
            return Ok(false);
        };
        let Some(client) = self.client.clone() else {
            return Err(AcpError::Closed("the agent is not running".into()));
        };
        match client
            .set_config_option(&self.provider_session, &option_id, json!(value))
            .await?
        {
            Some(catalog) => self.catalog = catalog,
            None => settings::set_current(&mut self.catalog, kind, value),
        }
        Ok(true)
    }

    /// Applies a change that needs no restart (see `Sessions::set_settings`).
    /// A chat mode is recorded and the agent given the `mode` value it
    /// selects, if any (Grok has none: its modes are all launch modes).
    async fn change_settings(&mut self, change: Change) -> Result<(), ApiError> {
        let failed = |e: AcpError| {
            ApiError::conflict(
                "CHAT_SETTINGS_FAILED",
                format!("The agent did not accept the setting: {e}"),
            )
        };
        let mut result = Ok(());
        for (kind, value) in [("model", change.model), ("mode", change.mode)] {
            let Some(value) = value else { continue };
            let offered = if kind == "model" {
                settings::offers(&self.catalog, kind, &value)
            } else {
                settings::offers_mode(self.harness, &self.catalog, &value)
            };
            if !offered {
                result = Err(ApiError::bad_request(
                    if kind == "model" {
                        "MODEL_NOT_OFFERED"
                    } else {
                        "PERMISSION_MODE_NOT_OFFERED"
                    },
                    format!("This agent does not offer {value:?} right now."),
                ));
                break;
            }
            let value = if kind == "mode" {
                self.mode = value.clone();
                match settings::agent_mode(self.harness, &value) {
                    Some(agent) => agent.to_string(),
                    None => continue,
                }
            } else {
                value
            };
            match self.set_option(kind, &value).await {
                Ok(true) => {}
                Ok(false) => {
                    result = Err(ApiError::bad_request(
                        "CHAT_SETTING_UNSUPPORTED",
                        format!("This agent has no {kind} setting."),
                    ));
                    break;
                }
                Err(e) => {
                    result = Err(failed(e));
                    break;
                }
            }
        }
        // Record what did apply, including a first change before a failure.
        self.save_settings().await;
        result
    }

    // ── Commands ────────────────────────────────────────────────────────────

    async fn command(&mut self, command: Command) {
        match command {
            Command::Enqueue { turn_id, prompt } => self.queue.push_back((turn_id, prompt)),
            Command::Interrupt { reply } => {
                let target = self
                    .running
                    .as_ref()
                    .map(|r| r.turn_id.clone())
                    .zip(self.client.clone());
                let result = match target {
                    Some((turn, client)) => {
                        // ACP: answer pending permission requests with "cancelled" when cancelling.
                        self.cancel_approvals(Some(&turn)).await;
                        client.cancel(&self.provider_session).await.map_err(|e| {
                            ApiError::conflict("CHAT_DRIVER_UNAVAILABLE", e.to_string())
                        })
                    }
                    None => Err(ApiError::conflict(
                        "CHAT_NO_ACTIVE_TURN",
                        "No turn is running.",
                    )),
                };
                let _ = reply.send(result);
            }
            Command::Resolve {
                request_id,
                option_id,
                answers,
                reply,
            } => {
                let _ = reply.send(self.resolve(&request_id, &option_id, answers).await);
            }
            Command::Settings { change, reply } => {
                let _ = reply.send(self.change_settings(change).await);
            }
            Command::Restart { reply, .. } => {
                // Handled in `serve`, which owns the process.
                let _ = reply.send(Err(driver_unavailable()));
            }
            // Handled in `serve`, which owns the process.
            Command::Relaunch => {}
            Command::Terminate { reply } => {
                // Handled in `serve`, which owns the process.
                let _ = reply.send(());
            }
        }
    }

    async fn resolve(
        &mut self,
        request_id: &str,
        option_id: &str,
        answers: Option<Value>,
    ) -> Result<(), ApiError> {
        let Some(approval) = self.approvals.remove(request_id) else {
            return Err(ApiError::conflict(
                "CHAT_REQUEST_NOT_PENDING",
                "This request is no longer waiting for a decision.",
            ));
        };
        let allow = approval
            .options
            .iter()
            .find(|(id, _)| id == option_id)
            .map(|(_, kind)| kind.starts_with("allow"));
        let Some(allow) = allow else {
            self.approvals.insert(request_id.to_string(), approval);
            return Err(ApiError::bad_request(
                "CHAT_DECISION_NOT_OFFERED",
                "That choice was not offered for this request.",
            ));
        };
        // A question request's allow choice carries the answers; its reject choice (Skip) none.
        let checked = match (&approval.questions, allow) {
            (Some(questions), true) => Some(match &answers {
                Some(a) => check_answers(questions, a)
                    .map_err(|message| ApiError::bad_request("CHAT_ANSWERS_INVALID", message)),
                None => Err(ApiError::bad_request(
                    "CHAT_ANSWERS_REQUIRED",
                    "Answer the questions before submitting.",
                )),
            }),
            _ => None,
        };
        let answers = match checked {
            Some(Ok(())) => answers,
            Some(Err(err)) => {
                self.approvals.insert(request_id.to_string(), approval);
                return Err(err);
            }
            None => None,
        };
        let always = approval
            .options
            .iter()
            .any(|(id, kind)| id == option_id && kind == "allow_always");
        let grant = approval.tool.filter(|_| always);
        approval.responder.respond(match &answers {
            Some(answers) => PermissionOutcome::Answered {
                option_id: option_id.to_string(),
                answers: answers.clone(),
            },
            None => PermissionOutcome::Selected(option_id.to_string()),
        });
        let activity_id = approval.activity_id;
        let option = option_id.to_string();
        let id = self.session_id.clone();
        let still_waiting = !self.approvals.is_empty();
        self.commit(move |c| {
            let now = Utc::now();
            let mut detail = conversation::get_activity(c, &activity_id)?
                .map(|a| a.detail)
                .unwrap_or(json!({}));
            detail["decision"] = json!(option);
            if let Some(answers) = answers {
                detail["answers"] = answers;
            }
            if let Some(tool) = grant
                && let Some(bot) = bots::owner(c, &id)?
            {
                bots::grant(c, &bot, &tool, now)?;
            }
            conversation::update_activity(
                c,
                &activity_id,
                &ActivityPatch {
                    status: Some("resolved".into()),
                    detail: Some(detail),
                    ..Default::default()
                },
                now,
            )?;
            if !still_waiting {
                sessions::update(
                    c,
                    &id,
                    &SessionPatch {
                        activity_state: Some(activity::ACTIVE.into()),
                        ..Default::default()
                    },
                    now,
                )?;
            }
            Ok(())
        })
        .await;
        Ok(())
    }

    /// Answers "cancelled" to pending approvals (of one turn, or all).
    async fn cancel_approvals(&mut self, turn: Option<&str>) {
        let ids: Vec<String> = self
            .approvals
            .iter()
            .filter(|(_, a)| turn.is_none() || a.turn_id.as_deref() == turn)
            .map(|(id, _)| id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        let mut activities = Vec::new();
        for id in ids {
            if let Some(approval) = self.approvals.remove(&id) {
                approval.responder.respond(PermissionOutcome::Cancelled);
                activities.push(approval.activity_id);
            }
        }
        self.commit(move |c| {
            for activity_id in &activities {
                conversation::update_activity(
                    c,
                    activity_id,
                    &ActivityPatch {
                        status: Some("cancelled".into()),
                        ..Default::default()
                    },
                    Utc::now(),
                )?;
            }
            Ok(())
        })
        .await;
    }

    // ── Turns ───────────────────────────────────────────────────────────────

    async fn start_next_turn(&mut self) {
        if self.running.is_some() {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        let Some((turn_id, prompt)) = self.queue.pop_front() else {
            return;
        };

        let id = self.session_id.clone();
        let turn = turn_id.clone();
        self.commit(move |c| {
            let now = Utc::now();
            conversation::start_turn(c, &turn, now)?;
            sessions::update(
                c,
                &id,
                &SessionPatch {
                    activity_state: Some(activity::ACTIVE.into()),
                    last_turn_error: Some(String::new()),
                    ..Default::default()
                },
                now,
            )?;
            Ok(())
        })
        .await;

        let provider_session = self.provider_session.clone();
        let handle = tokio::spawn(async move { client.prompt(&provider_session, &prompt).await });
        self.running = Some(Running {
            turn_id,
            message_id: None,
            thought_id: None,
            plan_id: None,
            handle,
        });
    }

    async fn turn_finished(&mut self, result: Result<Result<StopReason, AcpError>, JoinError>) {
        let Some(running) = self.running.take() else {
            return;
        };
        let (state, message, code) = match result {
            Ok(Ok(StopReason::Cancelled)) => ("interrupted", String::new(), ""),
            Ok(Ok(StopReason::Refusal)) => (
                "failed",
                "The model declined to continue.".to_string(),
                "REFUSAL",
            ),
            Ok(Ok(StopReason::MaxTokens)) => ("completed", String::new(), "MAX_TOKENS"),
            Ok(Ok(_)) => ("completed", String::new(), ""),
            // The connection closed: `agent_gone` (next) fails the turn with
            // the agent's own last words. Park a handle that never finishes,
            // since a finished one must not be polled again.
            Ok(Err(AcpError::Closed(_))) => {
                self.running = Some(Running {
                    handle: tokio::spawn(std::future::pending()),
                    ..running
                });
                return;
            }
            Ok(Err(err)) => ("failed", err.to_string(), "AGENT_ERROR"),
            Err(join) => ("failed", format!("The turn stopped: {join}"), "AGENT_ERROR"),
        };
        self.cancel_approvals(Some(&running.turn_id)).await;
        let id = self.session_id.clone();
        let turn = running.turn_id;
        let activity_status = if state == "completed" {
            "completed"
        } else {
            "cancelled"
        };
        self.commit(move |c| {
            let now = Utc::now();
            conversation::finish_streaming(c, &turn, now)?;
            conversation::close_open_activities(c, &turn, activity_status, now)?;
            conversation::finish_turn(c, &turn, state, &message, code, now)?;
            sessions::update(
                c,
                &id,
                &SessionPatch {
                    activity_state: Some(activity::IDLE.into()),
                    last_turn_error: Some(if state == "failed" {
                        message.clone()
                    } else {
                        String::new()
                    }),
                    ..Default::default()
                },
                now,
            )?;
            Ok(())
        })
        .await;
    }

    // ── What the agent sends ────────────────────────────────────────────────

    async fn incoming(&mut self, incoming: Incoming) {
        match incoming {
            Incoming::Update { update, .. } => self.update(update).await,
            Incoming::PermissionRequest(request) => self.permission(request).await,
            Incoming::Closed { .. } => {}
        }
    }

    async fn update(&mut self, update: SessionUpdate) {
        // A title can arrive at any time.
        if let SessionUpdate::SessionInfo { title: Some(title) } = &update {
            let id = self.session_id.clone();
            let title = title.trim().to_string();
            if !title.is_empty() {
                self.commit(move |c| {
                    if sessions::get(c, &id)?.is_some_and(|s| !s.display_name_explicit) {
                        sessions::update(
                            c,
                            &id,
                            &SessionPatch {
                                display_name: Some(title),
                                ..Default::default()
                            },
                            Utc::now(),
                        )?;
                    }
                    Ok(())
                })
                .await;
            }
            return;
        }
        // Settings and usage can change between turns too.
        match update {
            SessionUpdate::ConfigOptions(catalog) => {
                self.catalog = catalog;
                self.save_settings().await;
                return;
            }
            SessionUpdate::CurrentMode { mode_id } => {
                settings::set_current(&mut self.catalog, "mode", &mode_id);
                self.save_settings().await;
                return;
            }
            SessionUpdate::AvailableCommands(list) => {
                // Written on every report, unchanged or not: `commands_at`
                // says how fresh the list is (see `commands`). Not activity,
                // and nothing a client shows, so no event; a failed write is
                // simply tried again on the agent's next report.
                let stored = commands::to_stored(&list);
                let id = self.session_id.clone();
                if let Err(err) = self
                    .store
                    .write(move |c| {
                        sessions::set_commands(c, &id, &stored, Utc::now())
                            .map(|()| ((), Vec::new()))
                    })
                    .await
                {
                    tracing::error!(session = %self.session_id, error = %format!("{err:#}"), "could not record the agent's commands");
                }
                return;
            }
            SessionUpdate::Usage { used, size } => {
                let id = self.session_id.clone();
                let (used, size) = (
                    i64::try_from(used).unwrap_or(i64::MAX),
                    i64::try_from(size).unwrap_or(i64::MAX),
                );
                self.quiet(move |c| {
                    sessions::update(
                        c,
                        &id,
                        &SessionPatch {
                            context_used: Some(used),
                            context_window: Some(size),
                            ..Default::default()
                        },
                        Utc::now(),
                    )
                    .map(|_| ())
                })
                .await;
                return;
            }
            _ => {}
        }
        let Some(running) = self.running.as_mut() else {
            return;
        };
        let turn = running.turn_id.clone();
        let sid = self.session_id.clone();

        match update {
            SessionUpdate::AgentMessageChunk { text } => {
                if text.is_empty() {
                    return;
                }
                let thought = running.thought_id.take();
                match running.message_id.clone() {
                    Some(message) => {
                        self.quiet(move |c| {
                            close_thought(c, thought)?;
                            conversation::append_message_text(c, &message, &text, Utc::now())
                        })
                        .await;
                    }
                    None => {
                        let message = new_id("msg");
                        running.message_id = Some(message.clone());
                        self.quiet(move |c| {
                            close_thought(c, thought)?;
                            conversation::insert_message(
                                c,
                                NewMessage {
                                    id: &message,
                                    session_id: &sid,
                                    turn_id: Some(&turn),
                                    role: "assistant",
                                    origin: "provider",
                                    text: &text,
                                    client_message_id: "",
                                    streaming: true,
                                },
                                Utc::now(),
                            )
                            .map(|_| ())
                        })
                        .await;
                    }
                }
            }
            SessionUpdate::AgentThoughtChunk { text } => {
                if text.is_empty() {
                    return;
                }
                running.message_id = None;
                match running.thought_id.clone() {
                    Some(thought) => {
                        self.quiet(move |c| {
                            let mut detail = conversation::get_activity(c, &thought)?
                                .map(|a| a.detail)
                                .unwrap_or(json!({}));
                            let joined =
                                format!("{}{}", detail["text"].as_str().unwrap_or(""), text);
                            detail["text"] = json!(joined);
                            conversation::update_activity(
                                c,
                                &thought,
                                &ActivityPatch {
                                    detail: Some(detail),
                                    ..Default::default()
                                },
                                Utc::now(),
                            )
                        })
                        .await;
                    }
                    None => {
                        let thought = new_id("act");
                        running.thought_id = Some(thought.clone());
                        self.quiet(move |c| {
                            conversation::insert_activity(
                                c,
                                NewActivity {
                                    id: &thought,
                                    session_id: &sid,
                                    turn_id: Some(&turn),
                                    activity_kind: "reasoning",
                                    status: "running",
                                    summary: "Thinking",
                                    detail: &json!({ "text": text }),
                                    request_id: "",
                                    provider_item_id: "",
                                },
                                Utc::now(),
                            )
                            .map(|_| ())
                        })
                        .await;
                    }
                }
            }
            SessionUpdate::ToolCall(call) => {
                running.message_id = None;
                let thought = running.thought_id.take();
                self.commit(move |c| {
                    close_thought(c, thought)?;
                    insert_tool(c, &sid, &turn, &call)
                })
                .await;
            }
            SessionUpdate::ToolCallUpdate(change) => {
                running.message_id = None;
                let thought = running.thought_id.take();
                let finished = matches!(change.status.as_deref(), Some("completed" | "failed"));
                let write = move |c: &Connection| {
                    close_thought(c, thought)?;
                    update_tool(c, &sid, &turn, &change)
                };
                if finished {
                    self.commit(write).await
                } else {
                    self.quiet(write).await
                }
            }
            SessionUpdate::Plan { entries } => {
                running.message_id = None;
                let entries: Vec<Value> = entries
                    .iter()
                    .map(|e| json!({ "content": e.content, "status": e.status, "priority": e.priority }))
                    .collect();
                let detail = json!({ "entries": entries });
                match running.plan_id.clone() {
                    Some(plan) => {
                        self.commit(move |c| {
                            conversation::update_activity(
                                c,
                                &plan,
                                &ActivityPatch {
                                    detail: Some(detail),
                                    ..Default::default()
                                },
                                Utc::now(),
                            )
                        })
                        .await;
                    }
                    None => {
                        let plan = new_id("act");
                        running.plan_id = Some(plan.clone());
                        self.commit(move |c| {
                            conversation::insert_activity(
                                c,
                                NewActivity {
                                    id: &plan,
                                    session_id: &sid,
                                    turn_id: Some(&turn),
                                    activity_kind: "plan",
                                    status: "running",
                                    summary: "Plan",
                                    detail: &detail,
                                    request_id: "",
                                    provider_item_id: "",
                                },
                                Utc::now(),
                            )
                            .map(|_| ())
                        })
                        .await;
                    }
                }
            }
            SessionUpdate::SessionInfo { .. }
            | SessionUpdate::ConfigOptions(_)
            | SessionUpdate::CurrentMode { .. }
            | SessionUpdate::Usage { .. }
            | SessionUpdate::AvailableCommands(_)
            | SessionUpdate::Other { .. } => {}
        }
    }

    /// The option to pick without asking, when the chat's mode is ours to
    /// enforce (`settings::Answers`): OpenCode's accept-edits and auto,
    /// Cursor's accept-edits and bypass. Like OpenCode's `--auto`, a request
    /// is allowed once and nothing is granted up front, so the user's deny
    /// rules, which never ask, still hold; only bypass allows always.
    fn auto_approval(&self, facts: &orc_acp::PermissionRequestFacts) -> Option<String> {
        let mode = self.chat_mode().unwrap_or_else(|| self.mode.clone());
        let edit = matches!(
            facts.tool_call.kind.as_deref(),
            Some("edit" | "delete" | "move")
        );
        let option = |kind: &str| {
            facts
                .options
                .iter()
                .find(|o| o.kind == kind)
                .map(|o| o.option_id.clone())
        };
        match settings::answers(self.harness, &mode) {
            Answers::Ask => None,
            Answers::Edits if !edit => None,
            Answers::Edits | Answers::All => option("allow_once"),
            Answers::AllAlways => option("allow_always").or_else(|| option("allow_once")),
        }
    }

    /// Whether the user said the bot this session belongs to may always use `tool`.
    async fn is_granted(&self, tool: String) -> bool {
        let id = self.session_id.clone();
        self.store
            .read(move |c| match bots::owner(c, &id)? {
                Some(bot) => bots::is_granted(c, &bot, &tool),
                None => Ok(false),
            })
            .await
            .unwrap_or(false)
    }

    async fn permission(&mut self, request: orc_acp::PermissionRequest) {
        let (mut facts, responder) = request.into_parts();
        let every_time = facts.tool.as_deref().is_some_and(plugins::asks_every_time);
        if every_time {
            facts.options.retain(|o| o.kind != "allow_always");
        }
        // Questions are never answered for the user, whatever the mode.
        if facts.questions.is_none()
            && let Some(option) = self.auto_approval(&facts)
        {
            responder.respond(PermissionOutcome::Selected(option));
            return;
        }
        if let Some(tool) = facts.tool.clone()
            && !every_time
            && self.is_granted(tool).await
            && let Some(option) = facts.options.iter().find(|o| o.kind == "allow_once")
        {
            responder.respond(PermissionOutcome::Selected(option.option_id.clone()));
            return;
        }
        let request_id = new_id("req");
        let activity_id = new_id("act");
        let turn = self.running.as_mut().map(|r| {
            r.message_id = None;
            r.turn_id.clone()
        });
        let options: Vec<Value> = facts
            .options
            .iter()
            .map(|o| json!({ "id": o.option_id, "name": o.name, "kind": o.kind }))
            .collect();
        let summary = facts
            .tool_call
            .title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Allow the agent to continue?".to_string());
        let mut detail = json!({
            "options": options,
            "toolCallId": facts.tool_call.tool_call_id,
            "toolKind": facts.tool_call.kind,
            "rawInput": facts.tool_call.raw_input,
            "locations": facts.tool_call.locations,
        });
        if let Some(questions) = &facts.questions {
            detail["questions"] = questions.clone();
        }
        // The user judges by what it does, not by the tool's name.
        let input = facts.tool_call.raw_input.as_ref().unwrap_or(&Value::Null);
        let described = facts
            .tool
            .as_deref()
            .and_then(|t| plugins::describe(t, input));
        let summary = match described {
            Some(described) => {
                if !described.text.is_empty() {
                    detail["preview"] = json!(described.text);
                }
                described.summary
            }
            None => summary,
        };
        self.approvals.insert(
            request_id.clone(),
            Approval {
                activity_id: activity_id.clone(),
                turn_id: turn.clone(),
                options: facts
                    .options
                    .iter()
                    .map(|o| (o.option_id.clone(), o.kind.clone()))
                    .collect(),
                questions: facts.questions.clone(),
                tool: facts.tool.clone(),
                responder,
            },
        );
        let sid = self.session_id.clone();
        let item = facts.tool_call.tool_call_id.clone();
        self.commit(move |c| {
            let now = Utc::now();
            conversation::insert_activity(
                c,
                NewActivity {
                    id: &activity_id,
                    session_id: &sid,
                    turn_id: turn.as_deref(),
                    activity_kind: "approval",
                    status: "pending",
                    summary: &summary,
                    detail: &detail,
                    request_id: &request_id,
                    provider_item_id: &item,
                },
                now,
            )?;
            sessions::update(
                c,
                &sid,
                &SessionPatch {
                    activity_state: Some(activity::WAITING_INPUT.into()),
                    ..Default::default()
                },
                now,
            )?;
            Ok(())
        })
        .await;
    }

    // ── Writing ─────────────────────────────────────────────────────────────

    /// Writes and announces now (with any earlier quiet writes).
    async fn commit<F>(&mut self, f: F)
    where
        F: FnOnce(&Connection) -> anyhow::Result<()> + Send + 'static,
    {
        let id = self.session_id.clone();
        if let Err(err) = self
            .store
            .write(move |c| {
                f(c)?;
                Ok(((), updated_event(c, &id)?))
            })
            .await
        {
            tracing::error!(session = %self.session_id, error = %format!("{err:#}"), "could not record chat change");
        }
        self.dirty = false;
    }

    /// Writes now; announced by the next flush.
    async fn quiet<F>(&mut self, f: F)
    where
        F: FnOnce(&Connection) -> anyhow::Result<()> + Send + 'static,
    {
        if let Err(err) = self
            .store
            .write(move |c| f(c).map(|()| ((), Vec::new())))
            .await
        {
            tracing::error!(session = %self.session_id, error = %format!("{err:#}"), "could not record chat change");
        }
        self.dirty = true;
    }

    async fn announce(&mut self) {
        self.commit(|_| Ok(())).await;
    }
}

fn close_thought(c: &Connection, thought: Option<String>) -> anyhow::Result<()> {
    if let Some(thought) = thought {
        conversation::update_activity(
            c,
            &thought,
            &ActivityPatch {
                status: Some("completed".into()),
                ..Default::default()
            },
            Utc::now(),
        )?;
    }
    Ok(())
}

/// A step's title; a tool of a bot's plugin in words. In a coding chat a tool
/// server of the user's own can have a plugin's name.
fn titled(c: &Connection, session: &str, title: &str) -> anyhow::Result<String> {
    Ok(match plugins::label(title) {
        Some(label) if bots::owner(c, session)?.is_some() => label,
        _ => title.to_string(),
    })
}

/// The words that can be web addresses in what the user wrote, the newest
/// first and not without end.
fn addresses(texts: &[String]) -> String {
    let words = texts.iter().flat_map(|text| text.split_whitespace());
    words
        .filter(|word| word.contains('.') && word.len() <= 2_000)
        .take(1_000)
        .collect::<Vec<_>>()
        .join(" ")
}

fn insert_tool(c: &Connection, session: &str, turn: &str, call: &ToolCall) -> anyhow::Result<()> {
    let summary = if call.title.trim().is_empty() {
        "Tool call".to_string()
    } else {
        titled(c, session, &call.title)?
    };
    conversation::insert_activity(
        c,
        NewActivity {
            id: &new_id("act"),
            session_id: session,
            turn_id: Some(turn),
            activity_kind: tool_activity_kind(call.kind.as_deref()),
            status: tool_status(call.status.as_deref()),
            summary: &summary,
            detail: &tool_detail(call),
            request_id: "",
            provider_item_id: &call.tool_call_id,
        },
        Utc::now(),
    )?;
    Ok(())
}

fn update_tool(
    c: &Connection,
    session: &str,
    turn: &str,
    change: &ToolCallUpdate,
) -> anyhow::Result<()> {
    let Some(existing) = conversation::find_by_provider_item(c, session, &change.tool_call_id)?
    else {
        // An update for a call we never saw: record it as a new call.
        let call = ToolCall {
            tool_call_id: change.tool_call_id.clone(),
            title: change.title.clone().unwrap_or_default(),
            kind: change.kind.clone(),
            status: change.status.clone(),
            text: change.text.clone().unwrap_or_default(),
            raw_input: change.raw_input.clone(),
            locations: change.locations.clone().unwrap_or_default(),
            diffs: change.diffs.clone().unwrap_or_default(),
        };
        return insert_tool(c, session, turn, &call);
    };
    let mut detail = existing.detail;
    if !detail.is_object() {
        detail = json!({});
    }
    if let Some(kind) = &change.kind {
        detail["toolKind"] = json!(kind);
    }
    if let Some(raw) = &change.raw_input {
        detail["rawInput"] = raw.clone();
    }
    if let Some(text) = &change.text {
        detail["text"] = json!(text);
    }
    if let Some(locations) = &change.locations {
        detail["locations"] = json!(locations);
    }
    if let Some(diffs) = &change.diffs {
        detail["diff"] = diff_stats::tool_files_value(diffs);
        detail["edits"] = file_diff::tool_edits_value(diffs);
    }
    let title = change.title.as_deref().filter(|t| !t.trim().is_empty());
    let summary = title.map(|t| titled(c, session, t)).transpose()?;
    conversation::update_activity(
        c,
        &existing.id,
        &ActivityPatch {
            activity_kind: change
                .kind
                .as_deref()
                .map(|k| tool_activity_kind(Some(k)).to_string()),
            status: change
                .status
                .as_deref()
                .map(|s| tool_status(Some(s)).to_string()),
            summary,
            detail: Some(detail),
        },
        Utc::now(),
    )
}

/// Checks the answers to a question request: an object keyed by question
/// text, each asked question answered with non-empty text (a chosen label or
/// the user's own words) or, for a multi-select, a non-empty list of them.
/// The answers go to the agent as they are; this only keeps a malformed
/// submission from reaching it.
fn check_answers(questions: &Value, answers: &Value) -> Result<(), String> {
    let Some(answers) = answers.as_object() else {
        return Err("answers must be an object of question text to answer".into());
    };
    let filled = |v: &Value| match v {
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(items) => {
            !items.is_empty()
                && items
                    .iter()
                    .all(|i| i.as_str().is_some_and(|s| !s.trim().is_empty()))
        }
        _ => false,
    };
    for question in questions.as_array().into_iter().flatten() {
        let Some(text) = question["question"].as_str() else {
            continue;
        };
        match answers.get(text) {
            Some(answer) if filled(answer) => {}
            _ => {
                return Err(format!(
                    "Answer every question first: \"{text}\" has no answer."
                ));
            }
        }
    }
    if let Some(extra) = answers.keys().find(|k| {
        !questions
            .as_array()
            .into_iter()
            .flatten()
            .any(|q| q["question"].as_str() == Some(k.as_str()))
    }) {
        return Err(format!("\"{extra}\" is not one of the questions."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_must_cover_every_question_and_nothing_else() {
        let questions = json!([
            { "question": "Which database?", "options": [{ "label": "SQLite" }, { "label": "Postgres" }] },
            { "question": "Which parts?", "multiSelect": true, "options": [{ "label": "API" }, { "label": "UI" }] },
        ]);
        let ok = json!({ "Which database?": "SQLite", "Which parts?": ["API", "UI"] });
        assert_eq!(check_answers(&questions, &ok), Ok(()));
        // The user's own words are an answer too.
        let own = json!({ "Which database?": "DuckDB, please", "Which parts?": ["API"] });
        assert_eq!(check_answers(&questions, &own), Ok(()));
        for bad in [
            json!("SQLite"),
            json!({ "Which database?": "SQLite" }),
            json!({ "Which database?": " ", "Which parts?": ["API"] }),
            json!({ "Which database?": "SQLite", "Which parts?": [] }),
            json!({ "Which database?": "SQLite", "Which parts?": ["API"], "Other?": "x" }),
        ] {
            assert!(check_answers(&questions, &bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_a_bots_tools_are_named_after_its_plugins() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE bots (id TEXT);
             CREATE TABLE bot_tasks (id TEXT, bot_id TEXT);
             INSERT INTO bots VALUES ('bot-1');
             INSERT INTO bot_tasks VALUES ('task-2', 'bot-1');",
        )
        .unwrap();
        let tool = "mcp__github__read_issue";
        for (session, title) in [
            ("bot-1", "GitHub: read issue"),
            ("task-2", "GitHub: read issue"),
            ("app-3", tool),
        ] {
            assert_eq!(titled(&c, session, tool).unwrap(), title);
        }
        assert_eq!(titled(&c, "bot-1", "Read a.md").unwrap(), "Read a.md");
    }

    #[test]
    fn tool_kinds_map_like_the_go_driver() {
        assert_eq!(tool_activity_kind(Some("execute")), "command");
        for k in ["edit", "delete", "move"] {
            assert_eq!(tool_activity_kind(Some(k)), "file_change");
        }
        assert_eq!(tool_activity_kind(Some("think")), "reasoning");
        for k in ["read", "search", "fetch", "other", "switch_mode"] {
            assert_eq!(tool_activity_kind(Some(k)), "mcp_tool");
        }
        assert_eq!(tool_activity_kind(None), "mcp_tool");
        assert_eq!(tool_status(Some("pending")), "running");
        assert_eq!(tool_status(Some("in_progress")), "running");
        assert_eq!(tool_status(Some("completed")), "completed");
        assert_eq!(tool_status(Some("failed")), "failed");
    }
}
