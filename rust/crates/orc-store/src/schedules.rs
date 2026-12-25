//! Scheduled prompts and their run history. Use inside [`crate::Store::write`]
//! / [`crate::Store::read`].
//!
//! The store only keeps rows; when a schedule is next due (`next_run_at`) is
//! worked out by the daemon, which owns the cron and timezone rules.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::{format_time, parse_time};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    pub id: String,
    pub project_id: String,
    pub name: String,
    /// The message sent when the schedule fires.
    pub prompt: String,
    /// For a new chat: the agent, model, approval mode and plan mode it
    /// starts with; empty for the defaults. Unused when `session_id` is set.
    pub harness: String,
    pub model: String,
    pub permission_mode: String,
    pub plan_mode: bool,
    /// A five-field cron expression, evaluated in `timezone`. Exactly one of
    /// `cron` and `run_at` is set.
    pub cron: Option<String>,
    /// Fire once, at this time.
    pub run_at: Option<DateTime<Utc>>,
    /// IANA timezone name (`Europe/Stockholm`) the cron expression is read in.
    pub timezone: String,
    /// Send the prompt to this chat instead of starting a new one.
    pub session_id: Option<String>,
    pub enabled: bool,
    /// When it fires next; `None` when nothing is left to run.
    pub next_run_at: Option<DateTime<Utc>>,
    pub last_run_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// One firing of a schedule, or a firing that was skipped or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleRun {
    pub id: i64,
    pub schedule_id: String,
    /// `started`, `skipped` or `failed`.
    pub status: String,
    /// The chat the run started or sent to.
    pub session_id: Option<String>,
    pub due_at: DateTime<Utc>,
    pub fired_at: DateTime<Utc>,
    /// Why it was skipped or failed.
    pub note: String,
}

const COLUMNS: &str = "id, project_id, name, prompt, harness, model, permission_mode, plan_mode,
    cron, run_at, timezone, session_id, enabled, next_run_at, last_run_at, created_at, updated_at";

fn opt_time(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<DateTime<Utc>>> {
    let raw: Option<String> = row.get(column)?;
    raw.as_deref().map(parse_time).transpose()
}

fn from_row(row: &Row<'_>) -> rusqlite::Result<Schedule> {
    Ok(Schedule {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        name: row.get("name")?,
        prompt: row.get("prompt")?,
        harness: row.get("harness")?,
        model: row.get("model")?,
        permission_mode: row.get("permission_mode")?,
        plan_mode: row.get("plan_mode")?,
        cron: row.get("cron")?,
        run_at: opt_time(row, "run_at")?,
        timezone: row.get("timezone")?,
        session_id: row.get("session_id")?,
        enabled: row.get("enabled")?,
        next_run_at: opt_time(row, "next_run_at")?,
        last_run_at: opt_time(row, "last_run_at")?,
        created_at: parse_time(&row.get::<_, String>("created_at")?)?,
        updated_at: parse_time(&row.get::<_, String>("updated_at")?)?,
    })
}

fn run_from_row(row: &Row<'_>) -> rusqlite::Result<ScheduleRun> {
    Ok(ScheduleRun {
        id: row.get("id")?,
        schedule_id: row.get("schedule_id")?,
        status: row.get("status")?,
        session_id: row.get("session_id")?,
        due_at: parse_time(&row.get::<_, String>("due_at")?)?,
        fired_at: parse_time(&row.get::<_, String>("fired_at")?)?,
        note: row.get("note")?,
    })
}

/// Inserts the schedule, or updates the row with the same id. (Not `INSERT
/// OR REPLACE`: that deletes the old row first, and its runs with it.)
pub fn save(conn: &Connection, s: &Schedule) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO schedules ({COLUMNS})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT(id) DO UPDATE SET
                 project_id = excluded.project_id,
                 name = excluded.name,
                 prompt = excluded.prompt,
                 harness = excluded.harness,
                 model = excluded.model,
                 permission_mode = excluded.permission_mode,
                 plan_mode = excluded.plan_mode,
                 cron = excluded.cron,
                 run_at = excluded.run_at,
                 timezone = excluded.timezone,
                 session_id = excluded.session_id,
                 enabled = excluded.enabled,
                 next_run_at = excluded.next_run_at,
                 last_run_at = excluded.last_run_at,
                 created_at = excluded.created_at,
                 updated_at = excluded.updated_at"
        ),
        params![
            s.id,
            s.project_id,
            s.name,
            s.prompt,
            s.harness,
            s.model,
            s.permission_mode,
            s.plan_mode,
            s.cron,
            s.run_at.map(format_time),
            s.timezone,
            s.session_id,
            s.enabled,
            s.next_run_at.map(format_time),
            s.last_run_at.map(format_time),
            format_time(s.created_at),
            format_time(s.updated_at),
        ],
    )
    .context("save schedule")?;
    Ok(())
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<Schedule>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM schedules WHERE id = ?1"),
        params![id],
        from_row,
    )
    .optional()
    .context("get schedule")
}

/// Every schedule (or a project's), oldest first.
pub fn list(conn: &Connection, project_id: Option<&str>) -> Result<Vec<Schedule>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM schedules
             WHERE ?1 IS NULL OR project_id = ?1
             ORDER BY created_at, id"
        ))
        .context("prepare schedule list")?;
    stmt.query_map(params![project_id], from_row)
        .context("list schedules")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("read schedules")
}

/// Enabled schedules due at or before `now`, earliest first.
pub fn due(conn: &Connection, now: DateTime<Utc>) -> Result<Vec<Schedule>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM schedules
             WHERE enabled = 1 AND next_run_at IS NOT NULL AND next_run_at <= ?1
             ORDER BY next_run_at, id"
        ))
        .context("prepare due schedules")?;
    stmt.query_map(params![format_time(now)], from_row)
        .context("list due schedules")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("read due schedules")
}

/// Deletes the schedule and its runs. Returns it, or `None` if there was none.
pub fn delete(conn: &Connection, id: &str) -> Result<Option<Schedule>> {
    let Some(schedule) = get(conn, id)? else {
        return Ok(None);
    };
    conn.execute("DELETE FROM schedules WHERE id = ?1", params![id])
        .context("delete schedule")?;
    Ok(Some(schedule))
}

/// Deletes a project's schedules. Returns their ids.
pub fn delete_for_project(conn: &Connection, project_id: &str) -> Result<Vec<String>> {
    let ids = list(conn, Some(project_id))?
        .into_iter()
        .map(|s| s.id)
        .collect::<Vec<_>>();
    conn.execute(
        "DELETE FROM schedules WHERE project_id = ?1",
        params![project_id],
    )
    .context("delete project schedules")?;
    Ok(ids)
}

/// Deletes the schedules that send to a chat or are a bot's. Returns their ids.
pub fn delete_for_session(conn: &Connection, session_id: &str) -> Result<Vec<String>> {
    let ids = list(conn, None)?
        .into_iter()
        .filter(|s| s.session_id.as_deref() == Some(session_id))
        .map(|s| s.id)
        .collect::<Vec<_>>();
    conn.execute(
        "DELETE FROM schedules WHERE session_id = ?1",
        params![session_id],
    )
    .context("delete a session's schedules")?;
    Ok(ids)
}

/// Records a run (its `id` is assigned here) and returns it.
pub fn insert_run(conn: &Connection, run: &ScheduleRun) -> Result<ScheduleRun> {
    conn.execute(
        "INSERT INTO schedule_runs (schedule_id, status, session_id, due_at, fired_at, note)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            run.schedule_id,
            run.status,
            run.session_id,
            format_time(run.due_at),
            format_time(run.fired_at),
            run.note,
        ],
    )
    .context("record schedule run")?;
    Ok(ScheduleRun {
        id: conn.last_insert_rowid(),
        ..run.clone()
    })
}

/// Changes a run's outcome once the firing it recorded has finished.
pub fn finish_run(
    conn: &Connection,
    id: i64,
    status: &str,
    session_id: Option<&str>,
    note: &str,
) -> Result<()> {
    conn.execute(
        "UPDATE schedule_runs SET status = ?2, session_id = COALESCE(?3, session_id), note = ?4
         WHERE id = ?1",
        params![id, status, session_id, note],
    )
    .context("update schedule run")?;
    Ok(())
}

/// A schedule's most recent runs, newest first.
pub fn runs(conn: &Connection, schedule_id: &str, limit: usize) -> Result<Vec<ScheduleRun>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, schedule_id, status, session_id, due_at, fired_at, note
             FROM schedule_runs WHERE schedule_id = ?1 ORDER BY id DESC LIMIT ?2",
        )
        .context("prepare schedule runs")?;
    stmt.query_map(params![schedule_id, limit as i64], run_from_row)
        .context("list schedule runs")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("read schedule runs")
}

/// The newest run that started a chat, if any.
pub fn last_started(conn: &Connection, schedule_id: &str) -> Result<Option<ScheduleRun>> {
    conn.query_row(
        "SELECT id, schedule_id, status, session_id, due_at, fired_at, note
         FROM schedule_runs WHERE schedule_id = ?1 AND status = 'started'
         ORDER BY id DESC LIMIT 1",
        params![schedule_id],
        run_from_row,
    )
    .optional()
    .context("read last schedule run")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use chrono::Duration;

    fn schedule(id: &str, project: &str, next: Option<DateTime<Utc>>) -> Schedule {
        let now = Utc::now();
        Schedule {
            id: id.into(),
            project_id: project.into(),
            name: id.into(),
            prompt: "hello".into(),
            harness: String::new(),
            model: String::new(),
            permission_mode: String::new(),
            plan_mode: false,
            cron: Some("0 9 * * *".into()),
            run_at: None,
            timezone: "UTC".into(),
            session_id: None,
            enabled: true,
            next_run_at: next,
            last_run_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn run(schedule: &str, status: &str, session: Option<&str>) -> ScheduleRun {
        ScheduleRun {
            id: 0,
            schedule_id: schedule.into(),
            status: status.into(),
            session_id: session.map(Into::into),
            due_at: Utc::now(),
            fired_at: Utc::now(),
            note: String::new(),
        }
    }

    #[tokio::test]
    async fn save_get_list_due_and_delete() {
        let store = Store::open_in_memory().unwrap();
        let now = Utc::now();
        store
            .write(move |c| {
                save(c, &schedule("a", "p", Some(now - Duration::minutes(1))))?;
                save(c, &schedule("b", "p", Some(now + Duration::hours(1))))?;
                save(c, &schedule("c", "q", None))?;
                let mut off = schedule("d", "q", Some(now - Duration::hours(1)));
                off.enabled = false;
                save(c, &off)?;
                Ok(((), vec![]))
            })
            .await
            .unwrap();

        store
            .read(move |c| {
                assert_eq!(list(c, None)?.len(), 4);
                assert_eq!(list(c, Some("q"))?.len(), 2);
                let due_ids: Vec<_> = due(c, now)?.into_iter().map(|s| s.id).collect();
                assert_eq!(due_ids, ["a"], "only enabled schedules that are due");
                let a = get(c, "a")?.unwrap();
                assert_eq!(a.cron.as_deref(), Some("0 9 * * *"));
                assert!(get(c, "zzz")?.is_none());
                Ok(())
            })
            .await
            .unwrap();

        store
            .write(|c| {
                let mut a = get(c, "a")?.unwrap();
                a.name = "renamed".into();
                save(c, &a)?;
                assert_eq!(get(c, "a")?.unwrap().name, "renamed", "save replaces");
                insert_run(c, &run("a", "started", Some("s-1")))?;
                assert!(delete(c, "a")?.is_some());
                assert!(delete(c, "a")?.is_none());
                assert!(runs(c, "a", 10)?.is_empty(), "runs go with their schedule");
                assert_eq!(delete_for_project(c, "q")?.len(), 2);
                assert_eq!(list(c, None)?.len(), 1);
                Ok(((), vec![]))
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn runs_are_listed_newest_first_and_can_be_finished() {
        let store = Store::open_in_memory().unwrap();
        store
            .write(|c| {
                save(c, &schedule("a", "p", None))?;
                let first = insert_run(c, &run("a", "started", Some("s-1")))?;
                insert_run(c, &run("a", "skipped", None))?;
                let third = insert_run(c, &run("a", "started", None))?;
                finish_run(c, third.id, "failed", None, "no such project")?;

                let all = runs(c, "a", 10)?;
                assert_eq!(all.len(), 3);
                assert_eq!(all[0].status, "failed");
                assert_eq!(all[0].note, "no such project");
                assert_eq!(runs(c, "a", 1)?.len(), 1, "limit applies");
                assert_eq!(last_started(c, "a")?.unwrap().id, first.id);

                // Saving the schedule again keeps its runs.
                let mut a = get(c, "a")?.unwrap();
                a.enabled = false;
                save(c, &a)?;
                assert_eq!(runs(c, "a", 10)?.len(), 3);
                Ok(((), vec![]))
            })
            .await
            .unwrap();
    }
}
