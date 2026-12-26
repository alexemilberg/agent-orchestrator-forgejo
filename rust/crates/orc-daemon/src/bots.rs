//! Bots: lasting assistants with a name and a job, and the background tasks
//! they hand work to.
//!
//! - `GET/POST /api/v1/bots`, `GET/PATCH/DELETE /api/v1/bots/{id}`
//! - `GET /api/v1/bots/{id}/tasks`, `POST /api/v1/bots/{id}/tasks/{taskId}/stop`
//!
//! A bot is one session that never ends by itself ([`Sessions::open`]), in a
//! folder of its own; its conversation, messages, attachments and model go
//! through `/sessions/{id}/...` like any chat's. An agent answers one message
//! at a time, so a bot stays free to talk by giving longer work to a task: a
//! second session in the same folder, started with the bot's `start_task`
//! tool ([`Bots::call_tool`]). Once the task's agent has nothing more to do,
//! what it said last is its result ([`Bots::settle`]): the agent is stopped
//! and the result sent to the bot as a message, which it answers like one of
//! the user's.
//!
//! What it remembers is in [`crate::bot_memory`], its routines in
//! [`crate::schedules`] and [`crate::bot_routines`].

use std::collections::HashSet;
use std::sync::{Arc, Weak};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use chrono::{SubsecRound, Utc};
use orc_store::bots::{self as store, BotRecord, MemoryRecord, TaskRecord, task_state};
use orc_store::schedules::Schedule;
use orc_store::sessions::{self, SessionPatch, SessionRecord, activity};
use orc_store::{NewEvent, Store, conversation};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::agent::Harness;
use crate::attachments::Outgoing;
use crate::chat::new_id;
use crate::envelope::ApiError;
use crate::projects::MAX_DISPLAY_NAME_LEN;
use crate::sent;
use crate::sessions::{Kind, NewSession, SendInput, Sessions, activity_view, session_view};

/// How many tasks a bot can have under way at once.
pub const MAX_RUNNING_TASKS: i64 = 3;
/// How often a task is taken up again after the daemon restarted.
const MAX_RESUMES: i64 = 3;
const MAX_ROLE: usize = 200;
/// Fits, with everything else, on Windows' command line (32,767 characters).
const MAX_INSTRUCTIONS: usize = 8_000;
const MAX_TITLE: usize = 100;
pub(crate) const MAX_TASK_INSTRUCTIONS: usize = 30_000;
/// The longest result given to a bot; the whole answer stays in the task.
const MAX_RESULT: usize = 30_000;
/// How much of a task's text `check_task` and lists of tasks show.
const MAX_GLIMPSE: usize = 1_500;
/// How much of its last result a routine's next run is told.
const MAX_PREVIOUS: usize = 6_000;
/// How many tasks the app is sent, the newest first.
const MAX_LISTED: usize = 200;
/// How much of the last message a list of bots shows.
const MAX_PREVIEW: usize = 200;

pub struct Bots {
    pub(crate) store: Store,
    pub(crate) sessions: Arc<Sessions>,
    /// Held while a task is started, messaged, settled or stopped: only this
    /// service talks to tasks, so under it one cannot change on the way.
    lock: tokio::sync::Mutex<()>,
    me: Weak<Bots>,
}

/// A task to start.
struct NewTask {
    title: String,
    instructions: String,
    /// Said beside the instructions, unseen by the user.
    note: String,
    /// Empty but for a routine's run.
    routine_id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotInput {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub shape: Option<String>,
    /// Only when it is made; later through the session's settings.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub pinned: Option<bool>,
    /// The last conversation item the user has seen.
    #[serde(default)]
    pub read_sequence: Option<i64>,
}

pub(crate) fn internal(e: anyhow::Error) -> ApiError {
    ApiError::internal_cause("BOT_STORE_FAILED", "Failed to read or write the bot", &e)
}

pub(crate) fn not_found() -> ApiError {
    ApiError::not_found("BOT_NOT_FOUND", "Unknown bot")
}

fn task_not_found() -> ApiError {
    ApiError::not_found("TASK_NOT_FOUND", "This bot has no such task")
}

/// The most `max` characters of `text`, saying so when some are left out.
pub(crate) fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

/// One line of the user's, trimmed and checked for length.
pub(crate) fn line(value: &str, what: &str, max: usize) -> Result<String, ApiError> {
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if value.chars().count() > max {
        return Err(ApiError::bad_request(
            "BOT_FIELD_TOO_LONG",
            format!("The {what} must be {max} characters or fewer."),
        ));
    }
    Ok(value)
}

/// A colour's or shape's name: the app decides what there is.
fn look(value: &str) -> Result<String, ApiError> {
    let ok = value.len() <= 20 && value.bytes().all(|b| b.is_ascii_lowercase() || b == b'-');
    ok.then(|| value.to_string())
        .ok_or_else(|| ApiError::bad_request("BOT_LOOK_INVALID", "Unknown colour or shape."))
}

/// Changes `bot` and its `name` as asked, without storing it.
fn apply(bot: &mut BotRecord, name: &mut String, input: &BotInput) -> Result<(), ApiError> {
    if let Some(value) = &input.name {
        *name = line(value, "name", MAX_DISPLAY_NAME_LEN)?;
    }
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "BOT_NAME_REQUIRED",
            "Give the bot a name.",
        ));
    }
    if let Some(value) = &input.role {
        bot.role = line(value, "role", MAX_ROLE)?;
    }
    if let Some(value) = &input.instructions {
        let value = value.trim();
        if value.chars().count() > MAX_INSTRUCTIONS {
            return Err(ApiError::bad_request(
                "BOT_FIELD_TOO_LONG",
                format!("The instructions must be {MAX_INSTRUCTIONS} characters or fewer."),
            ));
        }
        bot.instructions = value.to_string();
    }
    if let Some(value) = &input.color {
        bot.color = look(value)?;
    }
    if let Some(value) = &input.shape {
        bot.shape = look(value)?;
    }
    if let Some(value) = input.pinned {
        bot.pinned = value;
    }
    Ok(())
}

/// What a bot's agent is told of who it is and what it remembers, after its
/// system prompt.
pub(crate) fn persona(name: &str, bot: &BotRecord, memories: &[MemoryRecord]) -> String {
    let mut out = format!("Your name is {name}.");
    if !bot.role.is_empty() {
        out.push_str(&format!(" Your job: {}", bot.role));
    }
    if !bot.instructions.is_empty() {
        out.push_str("\n\nHow the user wants you to work:\n");
        out.push_str(&bot.instructions);
    }
    if !memories.is_empty() {
        out.push_str("\n\nWhat you remember, each with its number:");
        for m in memories {
            out.push_str(&format!("\n{}. {}", m.id, m.text));
        }
    }
    out
}

/// The same for one of its tasks.
fn worker_persona(name: &str, bot: &BotRecord, memories: &[MemoryRecord]) -> String {
    let mut out = format!("You work for the bot {name}.");
    if !bot.role.is_empty() {
        out.push_str(&format!(" Its job: {}", bot.role));
    }
    if !bot.instructions.is_empty() {
        out.push_str("\n\nHow the user wants the bot, and so you, to work:\n");
        out.push_str(&bot.instructions);
    }
    if !memories.is_empty() {
        out.push_str("\n\nWhat the bot remembers, where it matters for your work:");
        for m in memories {
            out.push_str(&format!("\n- {}", m.text));
        }
    }
    out
}

pub(crate) fn event(kind: &'static str, id: &str) -> NewEvent {
    NewEvent {
        project_id: String::new(),
        session_id: Some(id.to_string()),
        event_type: kind,
        payload: json!({ "id": id, "sessionId": id }),
    }
}

fn bot_view(
    c: &rusqlite::Connection,
    bot: &BotRecord,
    session: &SessionRecord,
) -> anyhow::Result<Value> {
    let (last, unread) = store::latest(c, &bot.id, bot.read_sequence)?;
    let mut view = json!({
        "id": bot.id,
        "name": session.display_name,
        "role": bot.role,
        "instructions": bot.instructions,
        "color": bot.color,
        "shape": bot.shape,
        "pinned": bot.pinned,
        "createdAt": bot.created_at,
        "unread": unread,
        "runningTasks": store::running_tasks(c, &bot.id)?,
        "waitingTasks": store::waiting_tasks(c, &bot.id)?,
        "session": session_view(session),
    });
    if let Some(last) = last {
        view["lastMessage"] = json!({
            "role": last.role, "text": cut(&last.text, MAX_PREVIEW), "createdAt": last.created_at,
        });
    }
    Ok(view)
}

fn task_view(c: &rusqlite::Connection, task: &TaskRecord) -> anyhow::Result<Value> {
    let mut view = json!({
        "id": task.id,
        "botId": task.bot_id,
        "title": task.title,
        "instructions": task.instructions,
        "state": task.state,
        "createdAt": task.created_at,
    });
    if !task.routine_id.is_empty() {
        view["routineId"] = json!(task.routine_id);
    }
    if let Some(at) = task.finished_at {
        view["finishedAt"] = json!(at);
    }
    if !task.result.is_empty() {
        view["result"] = json!(cut(&task.result, MAX_GLIMPSE));
    }
    if task.state == task_state::RUNNING {
        let conv = conversation::load(c, &task.id)?;
        if let Some(step) = current_step(&conv) {
            view["step"] = json!(step);
        }
        let asks: Vec<Value> = questions(&conv).map(activity_view).collect();
        if !asks.is_empty() {
            view["approvals"] = json!(asks);
        }
    }
    Ok(view)
}

/// What a task waits for the user to say yes or no to.
fn questions(
    conv: &conversation::Conversation,
) -> impl Iterator<Item = &conversation::ActivityRecord> {
    conv.activities
        .iter()
        .filter(|a| a.activity_kind == "approval" && a.status == "pending")
}

/// What a task did last, in a few words.
fn current_step(conv: &conversation::Conversation) -> Option<String> {
    conv.activities
        .iter()
        .rev()
        .find(|a| a.activity_kind != "reasoning" && !a.summary.is_empty())
        .map(|a| cut(&a.summary, MAX_PREVIEW))
}

/// What was said last, in `turn` or in any.
fn last_answer<'a>(conv: &'a conversation::Conversation, turn: Option<&str>) -> Option<&'a str> {
    conv.messages
        .iter()
        .rev()
        .filter(|m| turn.is_none() || m.turn_id.as_deref() == turn)
        .find(|m| m.role == "assistant" && !m.text.trim().is_empty())
        .map(|m| m.text.trim())
}

/// A task's result as the bot is sent it.
fn result_message(task: &TaskRecord) -> String {
    let title = task.title.replace(['"', '<', '>'], "'");
    // Text from the web must not be able to end the block it stands in.
    let result = cut(&task.result, MAX_RESULT).replace("task_result", "task-result");
    let routine = if task.routine_id.is_empty() {
        ""
    } else {
        " routine=\"yes\""
    };
    format!(
        "<task_result task=\"{}\" title=\"{title}\"{routine} status=\"{}\">\n{result}\n</task_result>",
        task.id, task.state
    )
}

/// How a task that ran before the daemon stopped is taken up again.
fn resume_message(task: &TaskRecord) -> String {
    format!(
        "The app was restarted while you were working. See what is already done, then go on and finish. \
         This is the work, in case you no longer have it:\n\n{}",
        task.instructions
    )
}

impl Bots {
    pub fn new(store: Store, sessions: Arc<Sessions>) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            store,
            sessions,
            lock: tokio::sync::Mutex::new(()),
            me: me.clone(),
        })
    }

    // ── Bots ────────────────────────────────────────────────────────────────

    pub async fn list(&self) -> Result<Vec<Value>, ApiError> {
        self.store
            .read(|c| {
                let mut views = Vec::new();
                for bot in store::list(c)? {
                    if let Some(session) = sessions::get(c, &bot.id)? {
                        views.push(bot_view(c, &bot, &session)?);
                    }
                }
                Ok(views)
            })
            .await
            .map_err(internal)
    }

    pub async fn get(&self, id: &str) -> Result<Value, ApiError> {
        let id = id.to_string();
        self.store
            .read(
                move |c| match (store::get(c, &id)?, sessions::get(c, &id)?) {
                    (Some(bot), Some(session)) => Ok(Some(bot_view(c, &bot, &session)?)),
                    _ => Ok(None),
                },
            )
            .await
            .map_err(internal)?
            .ok_or_else(not_found)
    }

    pub(crate) async fn load(&self, id: &str) -> Result<(BotRecord, SessionRecord), ApiError> {
        let id = id.to_string();
        self.store
            .read(move |c| Ok(store::get(c, &id)?.zip(sessions::get(c, &id)?)))
            .await
            .map_err(internal)?
            .ok_or_else(not_found)
    }

    /// A new bot. Its agent starts with the first message.
    pub async fn create(&self, input: BotInput) -> Result<Value, ApiError> {
        let harness = Harness::ClaudeCode;
        let mut bot = BotRecord {
            id: String::new(),
            role: String::new(),
            instructions: String::new(),
            color: "blue".into(),
            shape: "circle".into(),
            pinned: false,
            read_sequence: 0,
            created_at: Utc::now(),
        };
        let mut name = String::new();
        apply(&mut bot, &mut name, &input)?;
        let model = self.sessions.offered_model(harness, input.model).await?;
        let new = NewSession {
            kind: Kind::Bot,
            folder: None,
            instructions: persona(&name, &bot, &[]),
            display_name: Some(name),
            harness,
            model,
            first: None,
        };
        let session = self
            .sessions
            .open(new, move |c, session| {
                bot.id = session.id.clone();
                store::insert(c, &bot)?;
                Ok(vec![event("bot_created", &bot.id)])
            })
            .await?;
        self.get(&session.id).await
    }

    pub async fn patch(&self, id: &str, input: BotInput) -> Result<Value, ApiError> {
        let (before, session) = self.load(id).await?;
        // Checked here for the answer, and applied to the row as it is then.
        let mut name = session.display_name.clone();
        apply(&mut before.clone(), &mut name, &input)?;
        let sid = id.to_string();
        let (renewed, _) = self
            .store
            .write(move |c| {
                let (Some(mut bot), Some(session)) =
                    (store::get(c, &sid)?, sessions::get(c, &sid)?)
                else {
                    return Ok((false, Vec::new()));
                };
                let mut name = session.display_name.clone();
                apply(&mut bot, &mut name, &input).map_err(|e| anyhow::anyhow!(e.message))?;
                if let Some(read) = input.read_sequence {
                    bot.read_sequence = read.clamp(bot.read_sequence, session.latest_sequence);
                }
                store::update(c, &bot)?;
                let instructions = persona(&name, &bot, &store::memories(c, &sid)?);
                let renewed = instructions != session.instructions;
                if renewed {
                    let patch = SessionPatch {
                        display_name: Some(name),
                        instructions: Some(instructions),
                        ..Default::default()
                    };
                    sessions::update(c, &sid, &patch, Utc::now())?;
                }
                Ok((renewed, vec![event("bot_updated", &sid)]))
            })
            .await
            .map_err(internal)?;
        if renewed {
            self.sessions.relaunch(id).await?;
        }
        self.get(id).await
    }

    /// Ends a bot and its tasks and removes its folder and what was said.
    pub async fn delete(&self, id: &str) -> Result<(), ApiError> {
        let _tasks = self.lock.lock().await;
        self.load(id).await?;
        let sid = id.to_string();
        let tasks = self
            .store
            .read(move |c| store::tasks(c, &sid))
            .await
            .map_err(internal)?;
        // Tasks first: they work in the bot's folder.
        for task in &tasks {
            self.sessions.terminate(&task.id).await?;
        }
        self.sessions.terminate(id).await?;
        let sid = id.to_string();
        self.store
            .write(move |c| {
                store::delete(c, &sid)?;
                Ok(((), vec![event("bot_deleted", &sid)]))
            })
            .await
            .map_err(internal)?;
        Ok(())
    }

    // ── Tasks ───────────────────────────────────────────────────────────────

    pub async fn tasks(&self, id: &str) -> Result<Vec<Value>, ApiError> {
        self.load(id).await?;
        let id = id.to_string();
        self.store
            .read(move |c| {
                store::tasks(c, &id)?
                    .iter()
                    .take(MAX_LISTED)
                    .map(|t| task_view(c, t))
                    .collect()
            })
            .await
            .map_err(internal)
    }

    /// The bot's task `id`.
    async fn task(&self, bot: &str, id: &str) -> Result<TaskRecord, ApiError> {
        let sid = id.trim().to_string();
        self.store
            .read(move |c| store::get_task(c, &sid))
            .await
            .map_err(internal)?
            .filter(|t| t.bot_id == bot)
            .ok_or_else(task_not_found)
    }

    async fn check_room(&self, bot: &str) -> Result<(), ApiError> {
        let id = bot.to_string();
        let running = self
            .store
            .read(move |c| store::running_tasks(c, &id))
            .await
            .map_err(internal)?;
        if running >= MAX_RUNNING_TASKS {
            return Err(ApiError::conflict(
                "TOO_MANY_TASKS",
                format!(
                    "{MAX_RUNNING_TASKS} tasks are already running, the most at once. \
                     Wait for one to finish, or stop one."
                ),
            ));
        }
        Ok(())
    }

    async fn start_task(&self, bot_id: &str, new: NewTask) -> Result<TaskRecord, ApiError> {
        let _tasks = self.lock.lock().await;
        let (bot, session) = self.load(bot_id).await?;
        if session.is_terminated {
            return Err(not_found());
        }
        let title = line(&new.title, "title", MAX_TITLE)?;
        let instructions = check_task_text(&new.instructions)?;
        if title.is_empty() {
            return Err(ApiError::bad_request(
                "TASK_TITLE_REQUIRED",
                "Give the task a title.",
            ));
        }
        self.check_room(bot_id).await?;
        let of = bot_id.to_string();
        let memories = self
            .store
            .read(move |c| store::memories(c, &of))
            .await
            .map_err(internal)?;
        let first = Outgoing {
            text: instructions.clone(),
            origin: "task",
            context: Some(new.note),
            ..Default::default()
        };
        let session_of = NewSession {
            kind: Kind::BotTask,
            folder: Some(session.workspace_path.clone().into()),
            display_name: Some(title.clone()),
            harness: Harness::of_record(&session.harness),
            model: session.model.clone(),
            instructions: worker_persona(&session.display_name, &bot, &memories),
            first: Some((new_id("turn"), first)),
        };
        let mut task = TaskRecord {
            id: String::new(),
            bot_id: bot.id,
            title,
            instructions,
            routine_id: new.routine_id,
            state: task_state::RUNNING.into(),
            result: String::new(),
            delivered_at: None,
            resumes: 0,
            created_at: Utc::now(),
            finished_at: None,
        };
        let mut row = task.clone();
        let session = self
            .sessions
            .open(session_of, move |c, session| {
                row.id = session.id.clone();
                store::insert_task(c, &row)?;
                Ok(vec![event("bot_updated", &row.bot_id)])
            })
            .await?;
        task.id = session.id;
        Ok(task)
    }

    /// Why a routine of the bot's cannot run now, if anything.
    pub async fn routine_blocked(&self, bot: &str, last_run: Option<&str>) -> Option<&'static str> {
        let (bot, last) = (bot.to_string(), last_run.unwrap_or("").to_string());
        self.store
            .read(move |c| {
                let last = store::get_task(c, &last)?;
                Ok(if last.is_some_and(|t| t.state == task_state::RUNNING) {
                    Some("The previous run is still working.")
                } else if store::running_tasks(c, &bot)? >= MAX_RUNNING_TASKS {
                    Some("The bot was already working on as many tasks as it can.")
                } else {
                    None
                })
            })
            .await
            .ok()
            .flatten()
    }

    /// Runs a routine once, as a background task. Returns the task's id.
    pub async fn start_routine(&self, bot: &str, s: &Schedule) -> Result<String, ApiError> {
        let id = s.id.clone();
        let last = self
            .store
            .read(move |c| store::last_result(c, &id))
            .await
            .map_err(internal)?;
        let mut note = sent::note(Utc::now(), Some(&s.timezone), None);
        note.push_str(" This is a run of a routine: the user set it up to happen on a schedule.");
        if let Some(last) = last {
            let at = last.finished_at.unwrap_or(last.created_at);
            // Text from the web must not be able to end the block it stands in.
            let result = cut(&last.result, MAX_PREVIOUS).replace("last_result", "last-result");
            note.push_str(&format!(
                " What the run before this one answered, for telling what is new:\n<last_result at=\"{}\">\n{result}\n</last_result>",
                at.format("%Y-%m-%d %H:%M UTC")
            ));
        }
        let new = NewTask {
            title: s.name.clone(),
            instructions: s.prompt.clone(),
            note,
            routine_id: s.id.clone(),
        };
        Ok(self.start_task(bot, new).await?.id)
    }

    /// Gives a task more to go on. One at work drops what it is doing and
    /// goes on with the message; a finished one is taken up again.
    async fn message_task(&self, bot: &str, id: &str, text: &str) -> Result<TaskRecord, ApiError> {
        let _tasks = self.lock.lock().await;
        let mut task = self.task(bot, id).await?;
        let text = check_task_text(text)?;
        match task.state.as_str() {
            task_state::STOPPED => {
                return Err(ApiError::conflict(
                    "TASK_STOPPED",
                    "This task was stopped for good. Start a new one.",
                ));
            }
            // Before the message, so it is not the message's turn that stops.
            // Nothing to stop when its turn just ended.
            task_state::RUNNING => {
                let _ = self.sessions.interrupt(&task.id).await;
            }
            _ => self.check_room(bot).await?,
        }
        self.sessions
            .send_from("task", &task.id, message(text, None))
            .await?;
        if task.state != task_state::RUNNING {
            task.state = task_state::RUNNING.into();
            task.result.clear();
            task.finished_at = None;
            task.delivered_at = None;
            task.resumes = 0;
            self.save(&task).await?;
        }
        Ok(task)
    }

    pub async fn stop_task(&self, bot: &str, id: &str) -> Result<TaskRecord, ApiError> {
        let _tasks = self.lock.lock().await;
        let mut task = self.task(bot, id).await?;
        if task.state == task_state::RUNNING {
            task.state = task_state::STOPPED.into();
            task.finished_at = Some(Utc::now());
            self.save(&task).await?;
            self.sessions.terminate(&task.id).await?;
        }
        Ok(task)
    }

    async fn save(&self, task: &TaskRecord) -> Result<(), ApiError> {
        let task = task.clone();
        self.store
            .write(move |c| {
                store::update_task(c, &task)?;
                Ok(((), vec![event("bot_updated", &task.bot_id)]))
            })
            .await
            .map_err(internal)?;
        Ok(())
    }

    /// Looks whether a task's agent is done: then records what came of it,
    /// stops the agent and tells the bot. One the daemon's restart broke off
    /// is taken up again.
    async fn settle(&self, id: &str) -> Result<(), ApiError> {
        let _tasks = self.lock.lock().await;
        let sid = id.to_string();
        let found = self
            .store
            .read(move |c| {
                let Some(task) = store::get_task(c, &sid)? else {
                    return Ok(None);
                };
                Ok(Some((task, conversation::load(c, &sid)?)))
            })
            .await
            .map_err(internal)?;
        let Some((mut task, conv)) = found else {
            return Ok(());
        };
        if task.state == task_state::RUNNING {
            if conv
                .turns
                .iter()
                .any(|t| matches!(t.state.as_str(), "queued" | "running"))
            {
                return Ok(());
            }
            let turn = conv.turns.last();
            let failed = |why: &str| (task_state::FAILED, why.to_string());
            let (state, result) = match turn.map(|t| (t.state.as_str(), t)) {
                // Not what an earlier turn said: that was told already.
                Some(("completed", t)) => match last_answer(&conv, Some(&t.id)) {
                    Some(text) => (task_state::COMPLETED, text.to_string()),
                    None => failed("The task ended without an answer."),
                },
                Some((_, t)) if t.failure_code == "DAEMON_RESTARTED" => {
                    if task.resumes < MAX_RESUMES {
                        task.resumes += 1;
                        self.save(&task).await?;
                        let text = resume_message(&task);
                        self.sessions
                            .send_from("task", &task.id, message(text, None))
                            .await?;
                        return Ok(());
                    }
                    failed("The app was restarted too many times while the task ran.")
                }
                Some((_, t)) if !t.error_message.is_empty() => failed(&t.error_message),
                _ => failed("The task was interrupted."),
            };
            task.state = state.into();
            task.result = result;
            // As precise as it is stored: it names the delivery below.
            task.finished_at = Some(Utc::now().trunc_subsecs(6));
            self.save(&task).await?;
            self.sessions.park(&task.id);
        }
        if task.delivered_at.is_none()
            && matches!(
                task.state.as_str(),
                task_state::COMPLETED | task_state::FAILED
            )
        {
            // The same each time it is tried, so the bot gets a result once.
            let at = task.finished_at.unwrap_or(task.created_at);
            let once = format!("{}-{}", task.id, at.timestamp_micros());
            self.sessions
                .send_from(
                    "task",
                    &task.bot_id,
                    message(result_message(&task), Some(once)),
                )
                .await?;
            task.delivered_at = Some(Utc::now());
            self.save(&task).await?;
        }
        Ok(())
    }

    /// Hands the bots the results the last daemon had sent them but that they
    /// had not answered when it stopped. Call once, at start-up.
    async fn deliver_again(&self) {
        let lost = match self.store.read(store::interrupted_results).await {
            Ok(lost) => lost,
            Err(err) => {
                tracing::warn!(error = %format!("{err:#}"), "could not read the bots' results");
                return;
            }
        };
        for result in lost {
            // One mark for each time, so a result that brings the daemon down
            // is not sent for ever.
            let sent = result.client_message_id;
            if sent.chars().rev().take_while(|c| *c == '+').count() >= MAX_RESUMES as usize {
                continue;
            }
            let again = message(result.text, Some(format!("{sent}+")));
            let bot = &result.bot_id;
            if let Err(err) = self.sessions.send_from("task", bot, again).await {
                tracing::warn!(%bot, error = %err.message, "could not send a bot a result again");
            }
        }
    }

    /// Settles every task that is not done with: at start-up, those the last
    /// daemon left.
    async fn settle_all(&self) {
        let open = match self.store.read(store::open_tasks).await {
            Ok(open) => open,
            Err(err) => {
                tracing::warn!(error = %format!("{err:#}"), "could not read the bots' tasks");
                return;
            }
        };
        for task in open {
            self.settle_logged(&task.id).await;
        }
    }

    async fn settle_logged(&self, id: &str) {
        if self.sessions.stopping() {
            return;
        }
        if let Err(err) = self.settle(id).await {
            tracing::warn!(task = %id, error = %err.message, "could not settle a bot's task");
        }
    }

    /// Has the apps look at a task's bot again.
    async fn tell_of_task(&self, id: &str) {
        let id = id.to_string();
        let told = self
            .store
            .write(move |c| {
                let bot = store::owner(c, &id)?;
                Ok(((), bot.iter().map(|b| event("bot_updated", b)).collect()))
            })
            .await;
        if let Err(err) = told {
            tracing::warn!(error = %format!("{err:#}"), "could not tell of a bot's task");
        }
    }

    // ── What it may do without asking ───────────────────────────────────────

    /// The tools the user lets the bot and its tasks use without asking.
    pub async fn grants(&self, id: &str) -> Result<Vec<Value>, ApiError> {
        self.load(id).await?;
        let id = id.to_string();
        let grants = self
            .store
            .read(move |c| store::grants(c, &id))
            .await
            .map_err(internal)?;
        Ok(grants
            .iter()
            .map(|(tool, at)| json!({ "tool": tool, "createdAt": at }))
            .collect())
    }

    /// Has the bot ask again before it uses `tool`.
    pub async fn revoke(&self, id: &str, tool: &str) -> Result<(), ApiError> {
        self.load(id).await?;
        let (id, tool) = (id.to_string(), tool.to_string());
        self.store
            .write(move |c| {
                let gone = store::revoke(c, &id, &tool)?;
                let events = gone.then(|| event("bot_updated", &id));
                Ok(((), events.into_iter().collect()))
            })
            .await
            .map_err(internal)?;
        Ok(())
    }

    /// Follows the tasks from here on, and takes up those left by the last
    /// daemon. Call once the sessions have their tools.
    pub fn spawn_watcher(&self) {
        let Some(me) = self.me.upgrade() else {
            return;
        };
        let mut changes = self.store.subscribe();
        let sessions = self.sessions.clone();
        sessions.spawn_task(async move {
            me.deliver_again().await;
            me.settle_all().await;
            // The tasks that wait for the user, as the bots were last told.
            let mut waiting = HashSet::new();
            loop {
                let change = tokio::select! {
                    change = changes.recv() => change,
                    () = me.sessions.stopped() => return,
                };
                match change {
                    Ok(change) => {
                        let activity = change.payload["activity"].as_str().unwrap_or("");
                        let rests = matches!(activity, activity::IDLE | activity::EXITED);
                        if let Some(id) = change.session_id
                            && change.event_type == "session_updated"
                            && change.project_id.is_empty()
                            && id.starts_with(Kind::BotTask.prefix())
                        {
                            let asks = activity == activity::WAITING_INPUT;
                            let changed = if asks {
                                waiting.insert(id.clone())
                            } else {
                                waiting.remove(&id)
                            };
                            if changed {
                                me.tell_of_task(&id).await;
                            }
                            if rests {
                                me.settle_logged(&id).await;
                            }
                        }
                    }
                    Err(RecvError::Lagged(_)) => me.settle_all().await,
                    Err(RecvError::Closed) => return,
                }
            }
        });
    }

    // ── The bot's tools ─────────────────────────────────────────────────────

    /// Runs one of [`tools`] or [`crate::bot_memory::tools`] for a bot: the
    /// text it answers with, or what went wrong. `None`: there is no such tool.
    pub async fn call_tool(
        &self,
        bot: &str,
        name: &str,
        args: &Value,
    ) -> Option<Result<String, String>> {
        let text = |key: &str| args[key].as_str().unwrap_or("");
        let id = text("task");
        let done = match name {
            "start_task" => self
                .start_task(
                    bot,
                    NewTask {
                        title: text("title").into(),
                        instructions: text("instructions").into(),
                        note: sent::note(Utc::now(), None, None),
                        routine_id: String::new(),
                    },
                )
                .await
                .map(|t| {
                    format!(
                        "Started {} ({}). It works in the background; its result will come to you as a message.",
                        t.id, t.title
                    )
                }),
            "check_task" => self.check_task(bot, id).await,
            "message_task" => self
                .message_task(bot, id, text("message"))
                .await
                .map(|t| format!("{} ({}) has your message and is at work.", t.id, t.title)),
            "stop_task" => self
                .stop_task(bot, id)
                .await
                .map(|t| format!("{} ({}) is {}.", t.id, t.title, t.state)),
            "remember" => self.remember(bot, text("text"), text("replaces")).await,
            "forget" => self.forget(bot, text("memory")).await,
            _ => return None,
        };
        Some(done.map_err(|e| e.message))
    }

    /// One task in detail, or without an id every recent one on a line.
    async fn check_task(&self, bot: &str, id: &str) -> Result<String, ApiError> {
        if id.trim().is_empty() {
            let sid = bot.to_string();
            let tasks = self
                .store
                .read(move |c| store::tasks(c, &sid))
                .await
                .map_err(internal)?;
            if tasks.is_empty() {
                return Ok("There are no tasks.".into());
            }
            let lines = tasks.iter().take(20);
            return Ok(lines
                .map(|t| format!("- {}: {} ({}{})", t.id, t.title, t.state, since(t)))
                .collect::<Vec<_>>()
                .join("\n"));
        }
        let task = self.task(bot, id).await?;
        let mut out = format!(
            "{}: {} ({}{})",
            task.id,
            task.title,
            task.state,
            since(&task)
        );
        if task.state == task_state::RUNNING {
            let sid = task.id.clone();
            let conv = self
                .store
                .read(move |c| conversation::load(c, &sid))
                .await
                .map_err(internal)?;
            for asked in questions(&conv) {
                out.push_str(&format!(
                    "\nWaits for the user to say yes or no, with the buttons shown in your chat: {}",
                    asked.summary
                ));
            }
            if let Some(step) = current_step(&conv) {
                out.push_str(&format!("\nLatest step: {step}"));
            }
            if let Some(text) = last_answer(&conv, None) {
                out.push_str(&format!("\nLast said: {}", cut(text, MAX_GLIMPSE)));
            }
        } else if !task.result.is_empty() {
            out.push_str(&format!("\nResult:\n{}", cut(&task.result, MAX_RESULT)));
        }
        Ok(out)
    }
}

fn since(task: &TaskRecord) -> String {
    let minutes = |from: chrono::DateTime<Utc>| (Utc::now() - from).num_minutes().max(0);
    match task.finished_at {
        Some(at) => format!(", ended {} min ago", minutes(at)),
        None => format!(", started {} min ago", minutes(task.created_at)),
    }
}

fn check_task_text(text: &str) -> Result<String, ApiError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(ApiError::bad_request(
            "TASK_TEXT_REQUIRED",
            "Say what the task should do.",
        ));
    }
    if text.chars().count() > MAX_TASK_INSTRUCTIONS {
        return Err(ApiError::bad_request(
            "TASK_TEXT_TOO_LONG",
            format!("Keep it to {MAX_TASK_INSTRUCTIONS} characters."),
        ));
    }
    Ok(text.to_string())
}

fn message(text: String, client_message_id: Option<String>) -> SendInput {
    SendInput {
        text,
        client_message_id,
        ..Default::default()
    }
}

/// A tool as MCP lists it. Each argument is a text: its name, what it is, and
/// whether it must be there.
pub(crate) fn tool(name: &str, description: &str, args: &[(&str, &str, bool)]) -> Value {
    let required: Vec<&str> = args.iter().filter(|a| a.2).map(|a| a.0).collect();
    let properties: serde_json::Map<String, Value> = args
        .iter()
        .map(|(name, about, _)| {
            (
                name.to_string(),
                json!({ "type": "string", "description": about }),
            )
        })
        .collect();
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
    })
}

/// A bot's tools for its tasks.
pub fn tools() -> Vec<Value> {
    let task = "The task's id, such as task-12.";
    vec![
        tool(
            "start_task",
            "Start a background task: a worker of yours with the same web and file tools that does one \
             piece of work on its own while you go on talking with the user. Returns at once. Its result \
             comes to you later as a message; don't wait for it. At most three run at a time.",
            &[
                (
                    "title",
                    "What the task is about, in a few words the user will recognize.",
                    true,
                ),
                (
                    "instructions",
                    "Everything the worker needs, as it sees nothing of this conversation: the goal, the \
                     facts that matter, links, file paths, and what to answer with.",
                    true,
                ),
            ],
        ),
        tool(
            "check_task",
            "See how your tasks are doing: without an id all recent ones on a line each, with one its \
             latest step or its result. For when the user asks; results come by themselves.",
            &[("task", "One task's id, such as task-12.", false)],
        ),
        tool(
            "message_task",
            "Tell a task something new: a correction, an addition, a follow-up. One at work turns to it at \
             once; a finished one takes up its work again and answers with a new result.",
            &[
                ("task", task, true),
                (
                    "message",
                    "What to tell it. It knows its own work, not this conversation.",
                    true,
                ),
            ],
        ),
        tool(
            "stop_task",
            "Stop a task for good, when its work is no longer wanted.",
            &[("task", task, true)],
        ),
    ]
}

// ── HTTP handlers ───────────────────────────────────────────────────────────

fn parse(body: &Bytes) -> Result<BotInput, ApiError> {
    serde_json::from_slice(body).map_err(|e| ApiError::invalid_json(&e))
}

pub async fn list_handler(State(s): State<Arc<Bots>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "bots": s.list().await? })))
}

pub async fn create_handler(
    State(s): State<Arc<Bots>>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let bot = s.create(parse(&body)?).await?;
    Ok((StatusCode::CREATED, Json(json!({ "bot": bot }))))
}

pub async fn get_handler(
    State(s): State<Arc<Bots>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "bot": s.get(&id).await? })))
}

pub async fn patch_handler(
    State(s): State<Arc<Bots>>,
    UrlPath(id): UrlPath<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "bot": s.patch(&id, parse(&body)?).await? })))
}

pub async fn delete_handler(
    State(s): State<Arc<Bots>>,
    State(schedules): State<Arc<crate::schedules::Schedules>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    s.delete(&id).await?;
    schedules.delete_session(&id).await;
    Ok(Json(json!({ "ok": true, "botId": id })))
}

pub async fn tasks_handler(
    State(s): State<Arc<Bots>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "tasks": s.tasks(&id).await? })))
}

pub async fn grants_handler(
    State(s): State<Arc<Bots>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "grants": s.grants(&id).await? })))
}

pub async fn revoke_handler(
    State(s): State<Arc<Bots>>,
    UrlPath((id, tool)): UrlPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    s.revoke(&id, &tool).await?;
    Ok(Json(json!({ "ok": true, "tool": tool })))
}

pub async fn stop_task_handler(
    State(s): State<Arc<Bots>>,
    UrlPath((id, task)): UrlPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let task = s.stop_task(&id, &task).await?;
    Ok(Json(json!({ "ok": true, "state": task.state })))
}
