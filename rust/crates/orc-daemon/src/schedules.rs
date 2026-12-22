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
//! - A run more than [`MISSED_RUN_GRACE`] late (the daemon was down) is
//!   skipped, not replayed; a schedule that missed many runs fires once.
//! - A schedule that starts new chats skips a run while the chat of its
//!   previous run is still working or waiting for an approval.
//! - A schedule whose project was removed, or whose chat ended, turns off.

use std::str::FromStr;
use std::sync::{Arc, Weak};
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

use crate::agent::Harness;
use crate::envelope::ApiError;
use crate::projects::MAX_DISPLAY_NAME_LEN;
use crate::sessions::{SendInput, Sessions, SpawnInput};

/// How late a run may be and still fire; later runs are skipped.
pub const MISSED_RUN_GRACE: TimeDelta = TimeDelta::hours(6);

/// The longest the scheduler sleeps before looking again.
const MAX_SLEEP: Duration = Duration::from_secs(60);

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
    /// Wakes the scheduler when a schedule changes.
    wake: Notify,
    /// Held while a schedule is changed or fired, so neither overwrites the other.
    lock: Mutex<()>,
    me: Weak<Schedules>,
}

/// `POST /schedules`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateInput {
    #[serde(default)]
    pub project_id: String,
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

/// What to do with a schedule that is due at `now`.
#[derive(Debug, PartialEq, Eq)]
enum Due {
    Fire,
    Skip(&'static str),
}

fn triage(due_at: DateTime<Utc>, now: DateTime<Utc>, previous_busy: bool) -> Due {
    if now - due_at > MISSED_RUN_GRACE {
        Due::Skip("Missed: the daemon was not running when this run was due.")
    } else if previous_busy {
        Due::Skip("The chat from the previous run is still working.")
    } else {
        Due::Fire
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

fn check_prompt(prompt: &str) -> Result<(), ApiError> {
    if prompt.trim().is_empty() {
        return Err(ApiError::bad_request(
            "SCHEDULE_PROMPT_REQUIRED",
            "The schedule needs a prompt to send.",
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
        "PROJECT_NOT_FOUND" | "SESSION_NOT_FOUND" | "SESSION_TERMINATED"
    )
}

impl Schedules {
    pub fn new(store: Store, sessions: Arc<Sessions>) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            store,
            sessions,
            wake: Notify::new(),
            lock: Mutex::new(()),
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
    ) -> Result<(), ApiError> {
        self.store
            .get_project(project_id)
            .await
            .map_err(internal)?
            .filter(|p| p.archived_at.is_none())
            .ok_or_else(|| ApiError::not_found("PROJECT_NOT_FOUND", "Unknown project"))?;
        if let Some(sid) = session_id {
            let sid = sid.to_string();
            let session = self
                .store
                .read(move |c| session_store::get(c, &sid))
                .await
                .map_err(internal)?
                .ok_or_else(|| ApiError::not_found("SESSION_NOT_FOUND", "Unknown session"))?;
            if session.project_id != project_id {
                return Err(ApiError::bad_request(
                    "SESSION_PROJECT_MISMATCH",
                    "The chat belongs to another project.",
                ));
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
        let project_id = input.project_id.trim().to_string();
        if project_id.is_empty() {
            return Err(ApiError::bad_request(
                "PROJECT_ID_REQUIRED",
                "projectId is required",
            ));
        }
        check_prompt(&input.prompt)?;
        let name = match trimmed(input.name) {
            n if n.is_empty() => default_name(&input.prompt),
            n => n,
        };
        check_name(&name)?;
        let session_id = Some(trimmed(input.session_id)).filter(|s| !s.is_empty());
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
        schedule.next_run_at = arm(&schedule, now)?;
        self.check_target(&schedule.project_id, schedule.session_id.as_deref())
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
            check_prompt(&prompt)?;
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
        if let Some(enabled) = input.enabled {
            s.enabled = enabled;
        }
        let rearm = s.cron != before.cron
            || s.run_at != before.run_at
            || s.timezone != before.timezone
            || s.enabled != before.enabled;
        let now = Utc::now();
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
        let _guard = self.lock.lock().await;
        let s = self.load(id).await?;
        let now = Utc::now();
        Ok(run_view(&self.fire(s, now, now, false).await?))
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
            let _guard = self.lock.lock().await;
            // Read again under the lock: it may have been changed or deleted.
            let s = match self.load(&s.id).await {
                Ok(s) if s.enabled && s.next_run_at.is_some_and(|at| at <= now) => s,
                _ => continue,
            };
            let due_at = s.next_run_at.unwrap_or(now);
            let busy = self.previous_run_busy(&s).await;
            let result = match triage(due_at, now, busy) {
                Due::Fire => self.fire(s, due_at, now, true).await,
                Due::Skip(why) => self.skip(s, due_at, now, why).await,
            };
            match result {
                Ok(run) => runs.push(run),
                Err(err) => tracing::warn!(error = ?err, "could not run a schedule"),
            }
        }
        runs
    }

    /// Whether the chat a new-chat schedule last started is still at work.
    async fn previous_run_busy(&self, s: &Schedule) -> bool {
        if s.session_id.is_some() {
            // Messages to one chat queue up behind each other.
            return false;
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
        session.is_some_and(|s| {
            !s.is_terminated
                && matches!(
                    s.activity_state.as_str(),
                    activity::STARTING | activity::ACTIVE | activity::WAITING_INPUT
                )
        })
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

    /// Sends the schedule's prompt. With `advance`, first moves the schedule
    /// to its next time and records the run, so a crash mid-way cannot send
    /// it twice.
    async fn fire(
        &self,
        mut s: Schedule,
        due_at: DateTime<Utc>,
        now: DateTime<Utc>,
        advance: bool,
    ) -> Result<ScheduleRun, ApiError> {
        if advance {
            Self::advance(&mut s, now);
        }
        s.last_run_at = Some(now);
        s.updated_at = now;
        let run = ScheduleRun {
            id: 0,
            schedule_id: s.id.clone(),
            status: "started".into(),
            session_id: s.session_id.clone(),
            due_at,
            fired_at: now,
            note: String::new(),
        };
        let saved = s.clone();
        let (mut run, _) = self
            .store
            .write(move |c| {
                store::save(c, &saved)?;
                let run = store::insert_run(c, &run)?;
                Ok((run, vec![changed(&saved)]))
            })
            .await
            .map_err(internal)?;

        let outcome = match &s.session_id {
            Some(sid) => self
                .sessions
                .send(
                    sid,
                    SendInput {
                        text: s.prompt.clone(),
                        client_message_id: Some(format!("schedule-{}-{}", s.id, run.id)),
                        attachments: Vec::new(),
                    },
                )
                .await
                .map(|_| sid.clone()),
            None => self
                .sessions
                .create(SpawnInput {
                    project_id: s.project_id.clone(),
                    // A coding chat in the schedule's project.
                    kind: None,
                    prompt: Some(s.prompt.clone()),
                    display_name: Some(s.name.clone()),
                    harness: Some(s.harness.clone()).filter(|h| !h.is_empty()),
                    mode: None,
                    model: Some(s.model.clone()).filter(|m| !m.is_empty()),
                    permission_mode: Some(s.permission_mode.clone()).filter(|m| !m.is_empty()),
                    plan_mode: s.plan_mode.then_some(true),
                })
                .await
                .and_then(|(session, _)| {
                    session["id"].as_str().map(str::to_string).ok_or_else(|| {
                        ApiError::internal("SCHEDULE_RUN_FAILED", "The new chat has no id")
                    })
                }),
        };

        let turn_off = outcome.as_ref().err().is_some_and(permanent);
        match &outcome {
            Ok(sid) => {
                run.session_id = Some(sid.clone());
                tracing::info!(schedule = %s.id, session = %sid, "ran a schedule");
            }
            Err(err) => {
                run.status = "failed".into();
                run.note = err.message.clone();
                tracing::warn!(schedule = %s.id, code = err.code, error = %err.message, "a scheduled run failed");
            }
        }
        let finished = run.clone();
        let id = s.id.clone();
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
        tokio::spawn(async move {
            loop {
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
                let sleep = next
                    .map(|at| (at - Utc::now()).to_std().unwrap_or(Duration::ZERO))
                    .unwrap_or(MAX_SLEEP)
                    .min(MAX_SLEEP);
                tokio::select! {
                    _ = tokio::time::sleep(sleep) => {}
                    _ = me.wake.notified() => {}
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
    fn late_or_overlapping_runs_are_skipped() {
        let now = utc(2026, 12, 20, 12, 0);
        assert_eq!(triage(now - TimeDelta::minutes(5), now, false), Due::Fire);
        assert_eq!(triage(now - TimeDelta::hours(5), now, false), Due::Fire);
        assert!(matches!(
            triage(now - TimeDelta::hours(7), now, false),
            Due::Skip(why) if why.starts_with("Missed")
        ));
        assert!(matches!(
            triage(now, now, true),
            Due::Skip(why) if why.contains("still working")
        ));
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
