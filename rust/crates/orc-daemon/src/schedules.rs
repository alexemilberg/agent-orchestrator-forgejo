//! Scheduled prompts: a message that starts a new chat, or is sent to an
//! existing one, on a cron expression or once at a set time.
//!
//! The daemon runs them, so they fire whether or not a desktop is connected.
//! One task sleeps until the earliest schedule is due (a minute at most, so
//! a suspended machine catches up soon after it wakes); creating or editing a
//! schedule wakes it early.
//!
//! Firing rules:
//! - The next run is recorded before the prompt is sent, so a crash cannot
//!   fire the same run twice.
//! - Missed runs (the daemon was down) are not replayed: a schedule fires once,
//!   for the latest time it missed, unless that is more than
//!   [`MISSED_RUN_GRACE`] ago.
//! - A schedule that starts new chats skips a run while the chat of its
//!   previous run is still working or waiting for an approval.
//! - A schedule that sends to a chat skips its runs while that chat is
//!   archived or marked done, and resumes when the chat is reopened. Running
//!   it by hand still sends, which reopens the chat like any message.
//! - A bot's schedule is a routine: each run is a background task of the bot's,
//!   whose result it tells in its chat. It skips a run while its previous one
//!   works, or while the bot has as many tasks as it can. One that runs only
//!   once has no next run, so it waits instead, [`MISSED_RUN_GRACE`] at most.
//! - A schedule whose project was removed, or whose chat ended, turns off.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Arc, Mutex as StdMutex, PoisonError, Weak};
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use chrono::{DateTime, TimeDelta, Utc};
use chrono_tz::Tz;
use croner::Cron;
use croner::parser::{CronParser, Seconds, Year};
use orc_store::schedules::{self as store, Schedule, ScheduleRun};
use orc_store::sessions::{self as session_store, activity};
use orc_store::{NewEvent, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify};

use crate::agent::{self, Harness};
use crate::bots::Bots;
use crate::envelope::ApiError;
use crate::projects::MAX_DISPLAY_NAME_LEN;
use crate::sessions::{self, SendInput, Sessions, SpawnInput};

/// How late a run may be and still fire; later runs are skipped.
pub const MISSED_RUN_GRACE: TimeDelta = TimeDelta::hours(6);

/// The longest the scheduler sleeps before looking again.
const MAX_SLEEP: Duration = Duration::from_secs(60);

/// How long the scheduler waits before looking again when a schedule is still
/// due after a pass (it waits for its bot, or could not be read or saved).
const RETRY_DELAY: Duration = Duration::from_secs(5);

/// How far in the past a one-off time may be when it is set (clock skew
/// between a desktop and a remote daemon).
const RUN_AT_SLACK: TimeDelta = TimeDelta::minutes(1);

/// Runs listed by `GET /schedules/{id}/runs` unless asked otherwise.
const DEFAULT_RUNS_LIMIT: usize = 20;
const MAX_RUNS_LIMIT: usize = 200;

/// The approval modes a schedule may start a chat with (Go's names).
const APPROVAL_MODES: &[&str] = &["default", "accept-edits", "auto", "bypass-permissions"];

pub struct Schedules {
    store: Store,
    sessions: Arc<Sessions>,
    bots: Arc<Bots>,
    /// Wakes the scheduler when a schedule changes.
    wake: Notify,
    /// Held while a schedule is changed or a run recorded, so neither
    /// overwrites the other. Not held while the prompt is sent: starting a
    /// chat can take a while.
    lock: Mutex<()>,
    /// Runs recorded but not finished sending: run id to schedule id.
    sending: Arc<StdMutex<HashMap<i64, String>>>,
    me: Weak<Schedules>,
}

/// A run that was recorded and is to be sent.
struct Started {
    schedule: Schedule,
    run: ScheduleRun,
    /// It waits when the bot turns out to have no room for it.
    waits: bool,
    sending: Sending,
}

/// Keeps a run in [`Schedules::sending`] until dropped.
struct Sending {
    runs: Arc<StdMutex<HashMap<i64, String>>>,
    id: i64,
}

impl Sending {
    fn new(runs: &Arc<StdMutex<HashMap<i64, String>>>, run: &ScheduleRun) -> Self {
        runs.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(run.id, run.schedule_id.clone());
        Self {
            runs: runs.clone(),
            id: run.id,
        }
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        self.runs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}

/// `POST /schedules`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateInput {
    #[serde(default)]
    pub project_id: String,
    /// `chat` for a schedule of plain chats: no project, and it starts (or
    /// sends to) a plain chat. `bot` for a routine of the bot `sessionId`. A
    /// coding schedule in a project otherwise.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub plan_mode: Option<bool>,
    #[serde(default)]
    pub cron: Option<String>,
    #[serde(default)]
    pub run_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// `PATCH /schedules/{id}`: absent fields stay as they are. Setting `cron`
/// makes it a recurring schedule, setting `runAt` a one-off.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchInput {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default)]
    pub plan_mode: Option<bool>,
    #[serde(default)]
    pub cron: Option<String>,
    #[serde(default)]
    pub run_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScheduleView<'a> {
    id: &'a str,
    /// `chat` (plain chats, no project), `bot` (a bot's routine) or `code`.
    kind: &'static str,
    project_id: &'a str,
    name: &'a str,
    prompt: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    harness: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    model: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    permission_mode: &'a str,
    plan_mode: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    cron: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    run_at: Option<DateTime<Utc>>,
    timezone: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<&'a str>,
    enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_run_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_run_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

pub fn schedule_view(s: &Schedule) -> Value {
    serde_json::to_value(ScheduleView {
        id: &s.id,
        kind: if is_routine(s) {
            KIND_BOT
        } else if is_plain(s) {
            KIND_CHAT
        } else {
            "code"
        },
        project_id: &s.project_id,
        name: &s.name,
        prompt: &s.prompt,
        harness: &s.harness,
        model: &s.model,
        permission_mode: &s.permission_mode,
        plan_mode: s.plan_mode,
        cron: s.cron.as_deref(),
        run_at: s.run_at,
        timezone: &s.timezone,
        session_id: s.session_id.as_deref(),
        enabled: s.enabled,
        next_run_at: s.next_run_at,
        last_run_at: s.last_run_at,
        created_at: s.created_at,
        updated_at: s.updated_at,
    })
    .unwrap_or(Value::Null)
}

pub fn run_view(r: &ScheduleRun) -> Value {
    let mut v = json!({
        "id": r.id,
        "scheduleId": r.schedule_id,
        "status": r.status,
        "dueAt": r.due_at,
        "firedAt": r.fired_at,
    });
    if let Some(sid) = &r.session_id {
        v["sessionId"] = json!(sid);
    }
    if !r.note.is_empty() {
        v["note"] = json!(r.note);
    }
    v
}

fn not_found() -> ApiError {
    ApiError::not_found("SCHEDULE_NOT_FOUND", "Unknown schedule")
}

fn internal(e: anyhow::Error) -> ApiError {
    ApiError::internal_cause(
        "SCHEDULE_STORE_FAILED",
        "Failed to read or write the schedule",
        &e,
    )
}

fn event(s: &Schedule, event_type: &'static str, payload: Value) -> NewEvent {
    NewEvent {
        project_id: s.project_id.clone(),
        session_id: None,
        event_type,
        payload,
    }
}

fn changed(s: &Schedule) -> NewEvent {
    event(
        s,
        "schedule_updated",
        json!({ "schedule": schedule_view(s) }),
    )
}

fn ran(s: &Schedule, run: &ScheduleRun) -> NewEvent {
    event(
        s,
        "schedule_run",
        json!({ "scheduleId": s.id, "run": run_view(run) }),
    )
}

/// Parses a five-field cron expression (minute hour day month weekday).
pub fn parse_cron(expr: &str) -> Result<Cron, ApiError> {
    CronParser::builder()
        .seconds(Seconds::Disallowed)
        .year(Year::Disallowed)
        .build()
        .parse(expr)
        .map_err(|e| {
            ApiError::bad_request(
                "INVALID_CRON",
                format!("{expr:?} is not a cron expression (minute hour day month weekday): {e}"),
            )
        })
}

pub fn parse_timezone(name: &str) -> Result<Tz, ApiError> {
    Tz::from_str(name).map_err(|_| {
        ApiError::bad_request(
            "INVALID_TIMEZONE",
            format!("{name:?} is not an IANA timezone such as \"Europe/Stockholm\"."),
        )
    })
}

/// The first time after `after` that `cron` matches in `tz`, if there is one.
pub fn next_cron_run(cron: &Cron, tz: Tz, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
    cron.find_next_occurrence(&after.with_timezone(&tz), false)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// When a recurring schedule fires next after `after`; `None` for a one-off
/// (it fires only at `run_at`) or a schedule with no time left to fire.
fn next_recurring(s: &Schedule, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let cron = parse_cron(s.cron.as_deref()?).ok()?;
    let tz = parse_timezone(&s.timezone).ok()?;
    next_cron_run(&cron, tz, after)
}

/// The latest time a schedule due since `due_at` should have fired by `now`:
/// for a recurring one that missed several runs, the last of them.
fn latest_due(s: &Schedule, due_at: DateTime<Utc>, now: DateTime<Utc>) -> DateTime<Utc> {
    let latest = || {
        let cron = parse_cron(s.cron.as_deref()?).ok()?;
        let tz = parse_timezone(&s.timezone).ok()?;
        cron.find_previous_occurrence(&now.with_timezone(&tz), true)
            .ok()
            .map(|t| t.with_timezone(&Utc))
    };
    latest().map_or(due_at, |at| at.max(due_at))
}

/// How long to sleep when the earliest next run is `next`.
fn sleep_for(next: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Duration {
    match next.map(|at| (at - now).to_std()) {
        Some(Ok(wait)) => wait.min(MAX_SLEEP),
        // Still due after a pass: do not spin on it.
        Some(Err(_)) => RETRY_DELAY,
        None => MAX_SLEEP,
    }
}

/// What [`Bots::start_routine`] refuses a run with when the bot is full.
const TOO_MANY_TASKS: &str = "TOO_MANY_TASKS";
const SKIP_BUSY: &str = "The chat from the previous run is still working.";
const SKIP_ARCHIVED: &str = "The chat is archived. Reopen it to resume.";
const SKIP_DONE: &str = "The chat is marked done. Reopen it to resume.";

/// What to do with a schedule that is due at `now`.
#[derive(Debug, PartialEq, Eq)]
enum Due {
    Fire,
    Skip(&'static str),
    /// Leave it due, and look again soon.
    Wait,
}

/// `blocked`: why the schedule cannot run right now, if anything; `waits`:
/// whether it then waits until it can.
fn triage(
    due_at: DateTime<Utc>,
    now: DateTime<Utc>,
    blocked: Option<&'static str>,
    waits: bool,
) -> Due {
    let late = now - due_at > MISSED_RUN_GRACE;
    match blocked {
        Some(_) if waits && !late => Due::Wait,
        Some(why) if waits || !late => Due::Skip(why),
        _ if late => Due::Skip("Missed: the daemon was not running when this run was due."),
        _ => Due::Fire,
    }
}

fn trimmed(s: Option<String>) -> String {
    s.as_deref().map(str::trim).unwrap_or_default().to_string()
}

/// A name from the prompt's first line, when none is given.
fn default_name(prompt: &str) -> String {
    let line = prompt.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let line = line.trim();
    if line.chars().count() <= 60 {
        line.to_string()
    } else {
        format!("{}…", line.chars().take(59).collect::<String>())
    }
}

fn check_name(name: &str) -> Result<(), ApiError> {
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "SCHEDULE_NAME_REQUIRED",
            "The schedule needs a name.",
        ));
    }
    if name.chars().count() > MAX_DISPLAY_NAME_LEN {
        return Err(ApiError::bad_request(
            "SCHEDULE_NAME_TOO_LONG",
            format!("A schedule name must be {MAX_DISPLAY_NAME_LEN} characters or fewer."),
        ));
    }
    Ok(())
}

/// A `routine`'s prompt is what its tasks are told, so it has their limit.
fn check_prompt(prompt: &str, routine: bool) -> Result<(), ApiError> {
    if prompt.trim().is_empty() {
        return Err(ApiError::bad_request(
            "SCHEDULE_PROMPT_REQUIRED",
            "The schedule needs a prompt to send.",
        ));
    }
    let most = crate::bots::MAX_TASK_INSTRUCTIONS;
    if routine && prompt.trim().chars().count() > most {
        return Err(ApiError::bad_request(
            "SCHEDULE_PROMPT_TOO_LONG",
            format!("Keep what the routine should do to {most} characters."),
        ));
    }
    Ok(())
}

fn check_agent(harness: &str, permission_mode: &str) -> Result<(), ApiError> {
    if !harness.is_empty() && Harness::parse(harness).is_none() {
        return Err(ApiError::bad_request(
            "UNKNOWN_HARNESS",
            format!(
                "Unknown agent {harness:?}: supported agents are {}.",
                Harness::supported()
            ),
        ));
    }
    if !permission_mode.is_empty() && !APPROVAL_MODES.contains(&permission_mode) {
        return Err(ApiError::bad_request(
            "INVALID_PERMISSION_MODE",
            format!(
                "Unknown approval mode {permission_mode:?}: use one of {}.",
                APPROVAL_MODES.join(", ")
            ),
        ));
    }
    Ok(())
}

/// `kind` for a schedule of plain chats.
const KIND_CHAT: &str = "chat";

/// `kind` for a bot's routine.
pub(crate) const KIND_BOT: &str = "bot";

/// A bot's routine: its `session_id` is the bot, and runs are its tasks.
fn is_routine(s: &Schedule) -> bool {
    s.project_id.is_empty() && s.session_id.as_deref().is_some_and(sessions::is_bot_id)
}

/// Whether a run that finds the bot busy waits for it: a routine that runs
/// only once has no next run.
fn waits(s: &Schedule) -> bool {
    is_routine(s) && s.cron.is_none()
}

/// Makes a one-off due again after a run of it (`before`) that did not happen,
/// unless it was changed meanwhile.
fn due_again(s: &mut Schedule, before: &Schedule, due_at: DateTime<Utc>) -> bool {
    let same = s.updated_at.timestamp_millis() == before.updated_at.timestamp_millis();
    if same {
        s.enabled = true;
        s.next_run_at = Some(due_at);
    }
    same
}

/// A schedule of plain chats or of a bot: stored without a project.
fn is_plain(s: &Schedule) -> bool {
    s.project_id.is_empty()
}

/// A plain chat's agent: only one that can drop its coding tools, and no
/// permission or plan mode (its tools only read the web).
fn check_plain_agent(s: &Schedule) -> Result<(), ApiError> {
    if is_routine(s) && !s.model.is_empty() {
        return Err(ApiError::bad_request(
            "MODEL_NOT_OFFERED",
            "A routine runs on its bot's model.",
        ));
    }
    let harness = Harness::parse(&s.harness).unwrap_or(Harness::ClaudeCode);
    if !s.harness.is_empty() && !agent::supports_chat(harness) {
        return Err(ApiError::bad_request(
            "HARNESS_NOT_SUPPORTED",
            format!("Plain chats run on Claude Code for now, not {}.", s.harness),
        ));
    }
    if !s.permission_mode.is_empty() || s.plan_mode {
        return Err(ApiError::bad_request(
            "INVALID_PERMISSION_MODE",
            "A plain chat has no approval or plan mode.",
        ));
    }
    Ok(())
}

/// Checks the trigger and works out when it fires first, from `now`.
fn arm(s: &Schedule, now: DateTime<Utc>) -> Result<Option<DateTime<Utc>>, ApiError> {
    let tz = parse_timezone(&s.timezone)?;
    match (&s.cron, s.run_at) {
        (Some(expr), None) => {
            let cron = parse_cron(expr)?;
            let next = next_cron_run(&cron, tz, now).ok_or_else(|| {
                ApiError::bad_request(
                    "INVALID_CRON",
                    format!("{expr:?} never matches a time from now on."),
                )
            })?;
            Ok(s.enabled.then_some(next))
        }
        (None, Some(at)) => {
            if s.enabled && at < now - RUN_AT_SLACK {
                return Err(ApiError::bad_request(
                    "RUN_AT_IN_PAST",
                    "The time to run at has already passed.",
                ));
            }
            Ok(s.enabled.then_some(at))
        }
        _ => Err(ApiError::bad_request(
            "SCHEDULE_TRIGGER_REQUIRED",
            "Give either cron (a recurring schedule) or runAt (a one-off), not both.",
        )),
    }
}

/// Whether a run's error means the schedule can never run again.
fn permanent(err: &ApiError) -> bool {
    matches!(
        err.code,
        "PROJECT_NOT_FOUND" | "SESSION_NOT_FOUND" | "SESSION_TERMINATED" | "BOT_NOT_FOUND"
    )
}

impl Schedules {
    pub fn new(store: Store, sessions: Arc<Sessions>, bots: Arc<Bots>) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            store,
            sessions,
            bots,
            wake: Notify::new(),
            lock: Mutex::new(()),
            sending: Arc::default(),
            me: me.clone(),
        })
    }

    async fn load(&self, id: &str) -> Result<Schedule, ApiError> {
        let id = id.to_string();
        self.store
            .read(move |c| store::get(c, &id))
            .await
            .map_err(internal)?
            .ok_or_else(not_found)
    }

    async fn check_target(
        &self,
        project_id: &str,
        session_id: Option<&str>,
        routine: bool,
    ) -> Result<(), ApiError> {
        // No project: a schedule of plain chats, whose chat (if any) is a
        // plain chat too (it has no project either).
        if !project_id.is_empty() {
            self.store
                .get_project(project_id)
                .await
                .map_err(internal)?
                .filter(|p| p.archived_at.is_none())
                .ok_or_else(|| ApiError::not_found("PROJECT_NOT_FOUND", "Unknown project"))?;
        }
        if let Some(sid) = session_id {
            let sid = sid.to_string();
            let session = self
                .store
                .read(move |c| session_store::get(c, &sid))
                .await
                .map_err(internal)?
                .ok_or_else(|| ApiError::not_found("SESSION_NOT_FOUND", "Unknown session"))?;
            if session.project_id != project_id {
                let message = if project_id.is_empty() {
                    "A schedule of plain chats sends to a plain chat, not to a project's chat."
                } else {
                    "The chat belongs to another project."
                };
                return Err(ApiError::bad_request("SESSION_PROJECT_MISMATCH", message));
            }
            if routine != sessions::is_bot(&session) || sessions::is_bot_task(&session) {
                let message = if routine {
                    "A routine is for a bot."
                } else {
                    "This is a bot: give it a routine (kind \"bot\")."
                };
                return Err(ApiError::bad_request("SESSION_PROJECT_MISMATCH", message));
            }
            if session.is_terminated {
                return Err(ApiError::conflict(
                    "SESSION_TERMINATED",
                    "This chat has ended.",
                ));
            }
        }
        Ok(())
    }

    pub async fn create(&self, input: CreateInput) -> Result<Value, ApiError> {
        let (plain, routine) = match input.kind.as_deref().map(str::trim) {
            None | Some("" | "code") => (false, false),
            Some(KIND_CHAT) => (true, false),
            Some(KIND_BOT) => (true, true),
            Some(other) => {
                return Err(ApiError::bad_request(
                    "KIND_NOT_SUPPORTED",
                    format!("Unknown schedule kind {other:?}: use \"code\", \"chat\" or \"bot\"."),
                ));
            }
        };
        // Plain chats and bots have no project: it is stored empty.
        let project_id = if plain {
            String::new()
        } else {
            input.project_id.trim().to_string()
        };
        if !plain && project_id.is_empty() {
            return Err(ApiError::bad_request(
                "PROJECT_ID_REQUIRED",
                "projectId is required",
            ));
        }
        check_prompt(&input.prompt, routine)?;
        let name = match trimmed(input.name) {
            n if n.is_empty() => default_name(&input.prompt),
            n => n,
        };
        check_name(&name)?;
        let session_id = Some(trimmed(input.session_id)).filter(|s| !s.is_empty());
        if routine && session_id.is_none() {
            return Err(ApiError::bad_request(
                "SESSION_ID_REQUIRED",
                "Say which bot the routine is for (sessionId).",
            ));
        }
        let now = Utc::now();
        let mut schedule = Schedule {
            id: uuid::Uuid::new_v4().to_string(),
            project_id,
            name,
            prompt: input.prompt,
            harness: trimmed(input.harness),
            model: trimmed(input.model),
            permission_mode: trimmed(input.permission_mode),
            plan_mode: input.plan_mode.unwrap_or(false),
            cron: Some(trimmed(input.cron)).filter(|c| !c.is_empty()),
            run_at: input.run_at,
            timezone: Some(trimmed(input.timezone))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "UTC".into()),
            session_id,
            enabled: input.enabled.unwrap_or(true),
            next_run_at: None,
            last_run_at: None,
            created_at: now,
            updated_at: now,
        };
        check_agent(&schedule.harness, &schedule.permission_mode)?;
        if plain {
            check_plain_agent(&schedule)?;
        }
        schedule.next_run_at = arm(&schedule, now)?;
        self.check_target(
            &schedule.project_id,
            schedule.session_id.as_deref(),
            routine,
        )
        .await?;

        let _guard = self.lock.lock().await;
        let saved = schedule.clone();
        self.store
            .write(move |c| {
                store::save(c, &saved)?;
                let ev = event(
                    &saved,
                    "schedule_created",
                    json!({ "schedule": schedule_view(&saved) }),
                );
                Ok(((), vec![ev]))
            })
            .await
            .map_err(internal)?;
        self.wake.notify_one();
        Ok(schedule_view(&schedule))
    }

    pub async fn list(&self, project: Option<String>) -> Result<Vec<Value>, ApiError> {
        let rows = self
            .store
            .read(move |c| store::list(c, project.as_deref()))
            .await
            .map_err(internal)?;
        Ok(rows.iter().map(schedule_view).collect())
    }

    pub async fn get(&self, id: &str) -> Result<Value, ApiError> {
        Ok(schedule_view(&self.load(id).await?))
    }

    pub async fn patch(&self, id: &str, input: PatchInput) -> Result<Value, ApiError> {
        let _guard = self.lock.lock().await;
        let mut s = self.load(id).await?;
        let before = s.clone();
        if let Some(name) = input.name {
            s.name = name.trim().to_string();
            check_name(&s.name)?;
        }
        if let Some(prompt) = input.prompt {
            check_prompt(&prompt, is_routine(&s))?;
            s.prompt = prompt;
        }
        if let Some(h) = input.harness {
            s.harness = h.trim().to_string();
        }
        if let Some(m) = input.model {
            s.model = m.trim().to_string();
        }
        if let Some(p) = input.permission_mode {
            s.permission_mode = p.trim().to_string();
        }
        if let Some(plan) = input.plan_mode {
            s.plan_mode = plan;
        }
        check_agent(&s.harness, &s.permission_mode)?;
        if is_plain(&s) {
            check_plain_agent(&s)?;
        }
        match (input.cron, input.run_at) {
            (Some(_), Some(_)) => {
                return Err(ApiError::bad_request(
                    "SCHEDULE_TRIGGER_REQUIRED",
                    "Give either cron (a recurring schedule) or runAt (a one-off), not both.",
                ));
            }
            (Some(expr), None) => {
                s.cron = Some(expr.trim().to_string());
                s.run_at = None;
            }
            (None, Some(at)) => {
                s.cron = None;
                s.run_at = Some(at);
            }
            (None, None) => {}
        }
        if let Some(tz) = input.timezone {
            s.timezone = tz.trim().to_string();
        }
        let now = Utc::now();
        let new_trigger = s.cron != before.cron || s.run_at != before.run_at;
        if let Some(enabled) = input.enabled {
            s.enabled = enabled;
        } else if new_trigger && before.run_at.is_some_and(|at| at <= now) {
            // A one-off whose time has passed is off because it is over, not
            // because it was turned off: a new time puts it back on.
            s.enabled = true;
        }
        let rearm = new_trigger || s.timezone != before.timezone || s.enabled != before.enabled;
        if rearm {
            s.next_run_at = arm(&s, now)?;
        }
        if s == before {
            return Ok(schedule_view(&s));
        }
        s.updated_at = now;
        let saved = s.clone();
        self.store
            .write(move |c| {
                store::save(c, &saved)?;
                Ok(((), vec![changed(&saved)]))
            })
            .await
            .map_err(internal)?;
        self.wake.notify_one();
        Ok(schedule_view(&s))
    }

    pub async fn delete(&self, id: &str) -> Result<(), ApiError> {
        let _guard = self.lock.lock().await;
        let id = id.to_string();
        let deleted = self
            .store
            .write(move |c| {
                let Some(s) = store::delete(c, &id)? else {
                    return Ok((false, vec![]));
                };
                let ev = event(&s, "schedule_deleted", json!({ "scheduleId": s.id }));
                Ok((true, vec![ev]))
            })
            .await
            .map_err(internal)?
            .0;
        if !deleted {
            return Err(not_found());
        }
        Ok(())
    }

    /// Deletes a removed project's schedules.
    pub async fn delete_project(&self, project_id: &str) {
        let _guard = self.lock.lock().await;
        let project = project_id.to_string();
        let result = self
            .store
            .write(move |c| {
                let ids = store::delete_for_project(c, &project)?;
                let events = ids
                    .into_iter()
                    .map(|id| NewEvent {
                        project_id: project.clone(),
                        session_id: None,
                        event_type: "schedule_deleted",
                        payload: json!({ "scheduleId": id }),
                    })
                    .collect();
                Ok(((), events))
            })
            .await;
        if let Err(err) = result {
            tracing::warn!(error = %format!("{err:#}"), "could not delete the removed project's schedules");
        }
    }

    /// Deletes a removed bot's routines.
    pub async fn delete_session(&self, session_id: &str) {
        let _guard = self.lock.lock().await;
        let session = session_id.to_string();
        let result = self
            .store
            .write(move |c| {
                let ids = store::delete_for_session(c, &session)?;
                let events = ids
                    .into_iter()
                    .map(|id| NewEvent {
                        project_id: String::new(),
                        session_id: None,
                        event_type: "schedule_deleted",
                        payload: json!({ "scheduleId": id }),
                    })
                    .collect();
                Ok(((), events))
            })
            .await;
        if let Err(err) = result {
            tracing::warn!(error = %format!("{err:#}"), "could not delete the removed bot's routines");
        }
    }

    pub async fn runs(&self, id: &str, limit: Option<usize>) -> Result<Vec<Value>, ApiError> {
        self.load(id).await?;
        let limit = limit.unwrap_or(DEFAULT_RUNS_LIMIT).clamp(1, MAX_RUNS_LIMIT);
        let id = id.to_string();
        let rows = self
            .store
            .read(move |c| store::runs(c, &id, limit))
            .await
            .map_err(internal)?;
        Ok(rows.iter().map(run_view).collect())
    }

    /// `POST /schedules/{id}/run`: fires the schedule now, off its timetable
    /// (when it fires next does not change).
    pub async fn run_now(&self, id: &str) -> Result<Value, ApiError> {
        let started = {
            let _guard = self.lock.lock().await;
            let s = self.load(id).await?;
            let now = Utc::now();
            self.begin(s, now, now, false).await?
        };
        Ok(run_view(&self.send(started).await?))
    }

    /// Fires (or skips) every schedule due at `now`. Returns the runs.
    pub async fn fire_due(&self, now: DateTime<Utc>) -> Vec<ScheduleRun> {
        let due = match self.store.read(move |c| store::due(c, now)).await {
            Ok(due) => due,
            Err(err) => {
                tracing::warn!(error = %format!("{err:#}"), "could not read the due schedules");
                return Vec::new();
            }
        };
        let mut runs = Vec::new();
        for s in due {
            let guard = self.lock.lock().await;
            // Read again under the lock: it may have been changed or deleted.
            let s = match self.load(&s.id).await {
                Ok(s) if s.enabled && s.next_run_at.is_some_and(|at| at <= now) => s,
                _ => continue,
            };
            let due_at = latest_due(&s, s.next_run_at.unwrap_or(now), now);
            let blocked = self.blocked(&s).await;
            let result = match triage(due_at, now, blocked, waits(&s)) {
                Due::Wait => continue,
                Due::Fire => match self.begin(s, due_at, now, true).await {
                    Ok(started) => {
                        drop(guard);
                        self.send(started).await
                    }
                    Err(err) => Err(err),
                },
                Due::Skip(why) => self.skip(s, due_at, now, why).await,
            };
            match result {
                Ok(run) => runs.push(run),
                Err(err) => tracing::warn!(error = ?err, "could not run a schedule"),
            }
        }
        runs
    }

    /// Why a due schedule should not run now: the chat it sends to is put
    /// away, or the chat it last started is still at work.
    async fn blocked(&self, s: &Schedule) -> Option<&'static str> {
        if let Some(bot) = s.session_id.as_deref().filter(|_| is_routine(s)) {
            let id = s.id.clone();
            let last = self
                .store
                .read(move |c| store::last_started(c, &id))
                .await
                .ok()
                .flatten()
                .and_then(|run| run.session_id);
            return self.bots.routine_blocked(bot, last.as_deref()).await;
        }
        if let Some(sid) = s.session_id.clone() {
            // Messages to one chat queue up behind each other, so a busy one
            // is fine. An ended one is not skipped: the run fails and turns
            // the schedule off.
            let session = self
                .store
                .read(move |c| session_store::get(c, &sid))
                .await
                .ok()
                .flatten()
                .filter(|chat| !chat.is_terminated)?;
            return if session.ends_at.is_some() {
                Some(SKIP_DONE)
            } else {
                session.done_at.is_some().then_some(SKIP_ARCHIVED)
            };
        }
        let starting = self
            .sending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .any(|id| *id == s.id);
        if starting {
            return Some(SKIP_BUSY);
        }
        let id = s.id.clone();
        let session = self
            .store
            .read(move |c| {
                let Some(run) = store::last_started(c, &id)? else {
                    return Ok(None);
                };
                match run.session_id {
                    Some(sid) => session_store::get(c, &sid),
                    None => Ok(None),
                }
            })
            .await
            .ok()
            .flatten();
        let busy = session.is_some_and(|s| {
            !s.is_terminated
                && matches!(
                    s.activity_state.as_str(),
                    activity::STARTING | activity::ACTIVE | activity::WAITING_INPUT
                )
        });
        busy.then_some(SKIP_BUSY)
    }

    /// Moves a due schedule past this run: to its next time, or off for a one-off.
    fn advance(s: &mut Schedule, now: DateTime<Utc>) {
        s.next_run_at = next_recurring(s, now);
        if s.cron.is_none() {
            s.enabled = false;
        }
        s.updated_at = now;
    }

    async fn skip(
        &self,
        mut s: Schedule,
        due_at: DateTime<Utc>,
        now: DateTime<Utc>,
        why: &'static str,
    ) -> Result<ScheduleRun, ApiError> {
        Self::advance(&mut s, now);
        let run = ScheduleRun {
            id: 0,
            schedule_id: s.id.clone(),
            status: "skipped".into(),
            session_id: None,
            due_at,
            fired_at: now,
            note: why.into(),
        };
        let (run, _) = self
            .store
            .write(move |c| {
                store::save(c, &s)?;
                let run = store::insert_run(c, &run)?;
                let events = vec![changed(&s), ran(&s, &run)];
                Ok((run, events))
            })
            .await
            .map_err(internal)?;
        tracing::info!(schedule = %run.schedule_id, reason = why, "skipped a scheduled run");
        Ok(run)
    }

    /// Records a run before it is sent, so a crash mid-way cannot send it
    /// twice; with `advance`, also moves the schedule to its next time. Call
    /// with the lock held, and release it before [`Self::send`].
    async fn begin(
        &self,
        mut s: Schedule,
        due_at: DateTime<Utc>,
        now: DateTime<Utc>,
        advance: bool,
    ) -> Result<Started, ApiError> {
        if advance {
            Self::advance(&mut s, now);
        }
        s.last_run_at = Some(now);
        s.updated_at = now;
        let run = ScheduleRun {
            id: 0,
            schedule_id: s.id.clone(),
            status: "started".into(),
            // A routine's run is a task, which is not there yet.
            session_id: s.session_id.clone().filter(|_| !is_routine(&s)),
            due_at,
            fired_at: now,
            note: String::new(),
        };
        let saved = s.clone();
        let (run, _) = self
            .store
            .write(move |c| {
                store::save(c, &saved)?;
                let run = store::insert_run(c, &run)?;
                Ok((run, vec![changed(&saved)]))
            })
            .await
            .map_err(internal)?;
        let sending = Sending::new(&self.sending, &run);
        Ok(Started {
            waits: advance && waits(&s),
            schedule: s,
            run,
            sending,
        })
    }

    /// Sends a recorded run's prompt and stores how it went.
    async fn send(&self, started: Started) -> Result<ScheduleRun, ApiError> {
        let Started {
            schedule: s,
            mut run,
            waits,
            sending: _sending,
        } = started;
        let outcome = match &s.session_id {
            Some(bot) if is_routine(&s) => self.bots.start_routine(bot, &s).await,
            Some(sid) => self
                .sessions
                .send(
                    sid,
                    SendInput {
                        text: s.prompt.clone(),
                        client_message_id: Some(format!("schedule-{}-{}", s.id, run.id)),
                        time_zone: Some(s.timezone.clone()),
                        ..Default::default()
                    },
                )
                .await
                .map(|_| sid.clone()),
            None => self
                .sessions
                .create(SpawnInput {
                    project_id: s.project_id.clone(),
                    // A plain chat for a schedule without a project; a coding
                    // chat in the schedule's project otherwise.
                    kind: is_plain(&s).then(|| KIND_CHAT.to_string()),
                    prompt: Some(s.prompt.clone()),
                    display_name: Some(s.name.clone()),
                    harness: Some(s.harness.clone()).filter(|h| !h.is_empty()),
                    mode: None,
                    model: Some(s.model.clone()).filter(|m| !m.is_empty()),
                    permission_mode: Some(s.permission_mode.clone()).filter(|m| !m.is_empty()),
                    plan_mode: s.plan_mode.then_some(true),
                    time_zone: Some(s.timezone.clone()),
                    ..Default::default()
                })
                .await
                .and_then(|(session, _)| {
                    session["id"].as_str().map(str::to_string).ok_or_else(|| {
                        ApiError::internal("SCHEDULE_RUN_FAILED", "The new chat has no id")
                    })
                }),
        };

        // The bot filled its last place after it was looked at.
        let waits = waits && matches!(&outcome, Err(err) if err.code == TOO_MANY_TASKS);
        let turn_off = outcome.as_ref().err().is_some_and(permanent);
        match &outcome {
            Ok(sid) => {
                run.session_id = Some(sid.clone());
                tracing::info!(schedule = %s.id, session = %sid, "ran a schedule");
            }
            Err(_) if waits => {
                run.status = "skipped".into();
                run.note = "The bot had no room for another task. It is tried again.".into();
            }
            Err(err) => {
                run.status = "failed".into();
                run.note = err.message.clone();
                tracing::warn!(schedule = %s.id, code = err.code, error = %err.message, "a scheduled run failed");
            }
        }
        let finished = run.clone();
        let id = s.id.clone();
        let before = s;
        // An edit reads and writes the schedule under the lock: without it
        // here, the edit could put back what this turns off.
        let _guard = self.lock.lock().await;
        self.store
            .write(move |c| {
                store::finish_run(
                    c,
                    finished.id,
                    &finished.status,
                    finished.session_id.as_deref(),
                    &finished.note,
                )?;
                // Read the schedule again: it may have been deleted meanwhile.
                let Some(mut s) = store::get(c, &id)? else {
                    return Ok(((), vec![]));
                };
                let mut events = vec![ran(&s, &finished)];
                if waits && due_again(&mut s, &before, finished.due_at) {
                    store::save(c, &s)?;
                    events.push(changed(&s));
                }
                if turn_off {
                    s.enabled = false;
                    s.next_run_at = None;
                    s.updated_at = Utc::now();
                    store::save(c, &s)?;
                    events.push(changed(&s));
                }
                Ok(((), events))
            })
            .await
            .map_err(internal)?;
        Ok(run)
    }

    /// Runs schedules as they come due, for the life of the daemon (and
    /// those that came due while it was down, within the grace period).
    pub fn spawn_runner(&self) {
        let Some(me) = self.me.upgrade() else {
            return;
        };
        // Tracked by the chats, so a stopping daemon waits for a run being
        // sent and this loop ends before the database is let go.
        let sessions = self.sessions.clone();
        sessions.spawn_task(async move {
            loop {
                if me.sessions.stopping() {
                    return;
                }
                me.fire_due(Utc::now()).await;
                let next = me
                    .store
                    .read(|c| {
                        Ok(store::list(c, None)?
                            .into_iter()
                            .filter(|s| s.enabled)
                            .filter_map(|s| s.next_run_at)
                            .min())
                    })
                    .await
                    .ok()
                    .flatten();
                let sleep = sleep_for(next, Utc::now());
                tokio::select! {
                    _ = tokio::time::sleep(sleep) => {}
                    _ = me.wake.notified() => {}
                    () = me.sessions.stopped() => return,
                }
            }
        });
    }
}

// ── HTTP handlers ───────────────────────────────────────────────────────────

fn parse<T: serde::de::DeserializeOwned + Default>(body: &Bytes) -> Result<T, ApiError> {
    if body.is_empty() {
        return Ok(T::default());
    }
    serde_json::from_slice(body).map_err(|e| ApiError::invalid_json(&e))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    #[serde(default)]
    project: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct RunsQuery {
    #[serde(default)]
    limit: Option<usize>,
}

pub async fn create_handler(
    State(s): State<Arc<Schedules>>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let schedule = s.create(parse(&body)?).await?;
    Ok((StatusCode::CREATED, Json(json!({ "schedule": schedule }))))
}

pub async fn list_handler(
    State(s): State<Arc<Schedules>>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "schedules": s.list(q.project).await? })))
}

pub async fn get_handler(
    State(s): State<Arc<Schedules>>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "schedule": s.get(&id).await? })))
}

pub async fn patch_handler(
    State(s): State<Arc<Schedules>>,
    UrlPath(id): UrlPath<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({ "schedule": s.patch(&id, parse(&body)?).await? }),
    ))
}

pub async fn delete_handler(
    State(s): State<Arc<Schedules>>,
    UrlPath(id): UrlPath<String>,
) -> Result<StatusCode, ApiError> {
    s.delete(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn run_handler(
    State(s): State<Arc<Schedules>>,
    UrlPath(id): UrlPath<String>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "run": s.run_now(&id).await? })),
    ))
}

pub async fn runs_handler(
    State(s): State<Arc<Schedules>>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<RunsQuery>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({ "runs": s.runs(&id, q.limit).await? })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    #[test]
    fn cron_runs_in_the_schedules_timezone() {
        let cron = parse_cron("0 9 * * *").unwrap();
        let tz = parse_timezone("Europe/Stockholm").unwrap();
        // Winter: Stockholm is UTC+1, so 09:00 there is 08:00 UTC.
        assert_eq!(
            next_cron_run(&cron, tz, utc(2026, 12, 20, 7, 0)),
            Some(utc(2026, 12, 20, 8, 0))
        );
        // Already past today's run: tomorrow.
        assert_eq!(
            next_cron_run(&cron, tz, utc(2026, 12, 20, 8, 0)),
            Some(utc(2026, 12, 21, 8, 0))
        );
        // Summer: UTC+2.
        assert_eq!(
            next_cron_run(&cron, tz, utc(2027, 7, 1, 0, 0)),
            Some(utc(2027, 7, 1, 7, 0))
        );
    }

    #[test]
    fn weekday_ranges_skip_the_weekend() {
        let cron = parse_cron("30 8 * * 1-5").unwrap();
        // 2026-12-19 is a Saturday.
        assert_eq!(
            next_cron_run(&cron, Tz::UTC, utc(2026, 12, 19, 12, 0)),
            Some(utc(2026, 12, 21, 8, 30)),
            "Monday"
        );
    }

    #[test]
    fn bad_crons_and_timezones_are_refused() {
        for expr in ["", "* * * *", "0 0 9 * * *", "61 * * * *", "every day"] {
            let err = parse_cron(expr).unwrap_err();
            assert_eq!(err.code, "INVALID_CRON", "{expr:?}");
        }
        assert_eq!(
            parse_timezone("Mars/Olympus").unwrap_err().code,
            "INVALID_TIMEZONE"
        );
    }

    #[test]
    fn a_run_without_room_is_due_again() {
        let now = utc(2026, 12, 20, 12, 0);
        let mut fired = schedule(None, Some(now));
        Schedules::advance(&mut fired, now);
        let mut s = fired.clone();
        assert!(due_again(&mut s, &fired, now));
        assert!(s.enabled && s.next_run_at == Some(now));
        // Not when the user turned it off or moved it in the meantime.
        let mut s = fired.clone();
        s.updated_at = now + TimeDelta::seconds(1);
        assert!(!due_again(&mut s, &fired, now));
        assert!(!s.enabled);
    }

    #[test]
    fn late_or_overlapping_runs_are_skipped() {
        let now = utc(2026, 12, 20, 12, 0);
        assert_eq!(
            triage(now - TimeDelta::minutes(5), now, None, false),
            Due::Fire
        );
        assert_eq!(
            triage(now - TimeDelta::hours(5), now, None, false),
            Due::Fire
        );
        assert!(matches!(
            triage(now - TimeDelta::hours(7), now, None, false),
            Due::Skip(why) if why.starts_with("Missed")
        ));
        let busy = |due_at, waits| triage(due_at, now, Some(SKIP_BUSY), waits);
        assert_eq!(busy(now, false), Due::Skip(SKIP_BUSY));
        // A bot's one-off waits, but not for ever.
        assert_eq!(busy(now - TimeDelta::hours(5), true), Due::Wait);
        assert_eq!(busy(now - TimeDelta::hours(7), true), Due::Skip(SKIP_BUSY));
        assert_eq!(triage(now, now, None, true), Due::Fire);
    }

    #[test]
    fn a_long_outage_is_measured_from_the_latest_missed_run() {
        // Hourly, down since 03:00: the 12:00 run is only 20 minutes late.
        let now = utc(2026, 12, 20, 12, 20);
        let hourly = schedule(Some("0 * * * *"), None);
        let due = latest_due(&hourly, utc(2026, 12, 20, 3, 0), now);
        assert_eq!(due, utc(2026, 12, 20, 12, 0));
        assert_eq!(triage(due, now, None, false), Due::Fire);

        // Daily at 03:00, down for days: today's run is too late as well.
        let daily = schedule(Some("0 3 * * *"), None);
        let due = latest_due(&daily, utc(2026, 12, 17, 3, 0), now);
        assert_eq!(due, utc(2026, 12, 20, 3, 0));
        assert!(matches!(triage(due, now, None, false), Due::Skip(_)));

        // Due this very minute, and in the schedule's own timezone.
        let mut stockholm = schedule(Some("0 9 * * *"), None);
        stockholm.timezone = "Europe/Stockholm".into();
        let nine = utc(2026, 12, 20, 8, 0);
        assert_eq!(latest_due(&stockholm, nine, nine), nine);
        let due = latest_due(&stockholm, utc(2026, 12, 18, 8, 0), now);
        assert_eq!(due, nine);

        // A one-off has only its own time.
        let at = utc(2026, 12, 20, 1, 0);
        assert_eq!(latest_due(&schedule(None, Some(at)), at, now), at);
    }

    #[test]
    fn the_scheduler_never_spins() {
        let now = utc(2026, 12, 20, 12, 0);
        assert_eq!(sleep_for(None, now), MAX_SLEEP);
        assert_eq!(
            sleep_for(Some(now + TimeDelta::seconds(9)), now),
            Duration::from_secs(9)
        );
        assert_eq!(sleep_for(Some(now + TimeDelta::days(1)), now), MAX_SLEEP);
        // Still due after a pass, so it could not be moved on.
        assert_eq!(
            sleep_for(Some(now - TimeDelta::minutes(1)), now),
            RETRY_DELAY
        );
    }

    fn schedule(cron: Option<&str>, run_at: Option<DateTime<Utc>>) -> Schedule {
        let now = Utc::now();
        Schedule {
            id: "s".into(),
            project_id: "p".into(),
            name: "n".into(),
            prompt: "hi".into(),
            harness: String::new(),
            model: String::new(),
            permission_mode: String::new(),
            plan_mode: false,
            cron: cron.map(Into::into),
            run_at,
            timezone: "UTC".into(),
            session_id: None,
            enabled: true,
            next_run_at: None,
            last_run_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn arming_checks_the_trigger() {
        let now = utc(2026, 12, 20, 12, 0);
        let s = schedule(Some("0 * * * *"), None);
        assert_eq!(arm(&s, now).unwrap(), Some(utc(2026, 12, 20, 13, 0)));

        let at = now + TimeDelta::hours(2);
        assert_eq!(arm(&schedule(None, Some(at)), now).unwrap(), Some(at));
        assert_eq!(
            arm(&schedule(None, Some(now - TimeDelta::hours(1))), now)
                .unwrap_err()
                .code,
            "RUN_AT_IN_PAST"
        );
        for s in [schedule(None, None), schedule(Some("0 * * * *"), Some(at))] {
            assert_eq!(arm(&s, now).unwrap_err().code, "SCHEDULE_TRIGGER_REQUIRED");
        }
        // February 30th never comes.
        assert_eq!(
            arm(&schedule(Some("0 0 30 2 *"), None), now)
                .unwrap_err()
                .code,
            "INVALID_CRON"
        );
        // A disabled schedule has no next run, and a past one-off may be kept off.
        let mut off = schedule(None, Some(now - TimeDelta::hours(1)));
        off.enabled = false;
        assert_eq!(arm(&off, now).unwrap(), None);
    }

    #[test]
    fn advancing_moves_recurring_schedules_on_and_ends_one_offs() {
        let now = utc(2026, 12, 20, 12, 0);
        let mut daily = schedule(Some("0 9 * * *"), None);
        Schedules::advance(&mut daily, now);
        assert_eq!(daily.next_run_at, Some(utc(2026, 12, 21, 9, 0)));
        assert!(daily.enabled);

        let mut once = schedule(None, Some(now));
        once.next_run_at = Some(now);
        Schedules::advance(&mut once, now);
        assert_eq!(once.next_run_at, None);
        assert!(!once.enabled);
    }

    #[test]
    fn names_default_to_the_prompts_first_line() {
        assert_eq!(
            default_name("\n  Triage open PRs  \nthen more"),
            "Triage open PRs"
        );
        let long = "x".repeat(80);
        assert_eq!(default_name(&long).chars().count(), 60);
    }
}
