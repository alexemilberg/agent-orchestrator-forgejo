//! Chat sessions. Use inside [`crate::Store::write`] / [`crate::Store::read`].

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::{format_time, parse_time};

/// What the agent last reported, as stored (the Go daemon's `activity_state`,
/// plus `starting` while the agent process is launched).
pub mod activity {
    pub const STARTING: &str = "starting";
    pub const ACTIVE: &str = "active";
    pub const IDLE: &str = "idle";
    pub const WAITING_INPUT: &str = "waiting_input";
    pub const EXITED: &str = "exited";
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    pub id: String,
    pub project_id: String,
    pub number: i64,
    pub display_name: String,
    /// The user named the session; an agent-suggested title does not replace it.
    pub display_name_explicit: bool,
    pub harness: String,
    pub workspace_path: String,
    pub activity_state: String,
    pub is_terminated: bool,
    pub provider_session_id: String,
    /// Why the agent could not be started, if it could not.
    pub provision_error: String,
    pub last_turn_error: String,
    pub latest_sequence: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_activity_at: DateTime<Utc>,
    /// Set while the chat's agent is stopped but the conversation can be
    /// resumed (after a daemon restart).
    pub hibernated_at: Option<DateTime<Utc>>,
}

/// Fields to change; `None` leaves a field as it is.
#[derive(Debug, Clone, Default)]
pub struct SessionPatch {
    pub display_name: Option<String>,
    pub activity_state: Option<String>,
    pub is_terminated: Option<bool>,
    pub provider_session_id: Option<String>,
    pub provision_error: Option<String>,
    pub last_turn_error: Option<String>,
    /// `Some(true)` marks the chat hibernated now, `Some(false)` clears it.
    pub hibernated: Option<bool>,
}

pub fn insert(conn: &Connection, s: &SessionRecord) -> Result<()> {
    conn.execute(
        "INSERT INTO sessions (id, project_id, number, display_name, display_name_explicit, harness,
             workspace_path, activity_state, is_terminated, provider_session_id, provision_error,
             last_turn_error, latest_sequence, created_at, updated_at, last_activity_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            s.id,
            s.project_id,
            s.number,
            s.display_name,
            s.display_name_explicit,
            s.harness,
            s.workspace_path,
            s.activity_state,
            s.is_terminated,
            s.provider_session_id,
            s.provision_error,
            s.last_turn_error,
            s.latest_sequence,
            format_time(s.created_at),
            format_time(s.updated_at),
            format_time(s.last_activity_at),
        ],
    )
    .context("insert session")?;
    Ok(())
}

/// The next per-project session number (1 for the first).
pub fn next_number(conn: &Connection, project_id: &str) -> Result<i64> {
    conn.query_row(
        "SELECT COALESCE(MAX(number), 0) + 1 FROM sessions WHERE project_id = ?1",
        [project_id],
        |r| r.get(0),
    )
    .context("next session number")
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<SessionRecord>> {
    conn.query_row("SELECT * FROM sessions WHERE id = ?1", [id], from_row)
        .optional()
        .context("get session")
}

/// Sessions, newest first; all of them or one project's.
pub fn list(conn: &Connection, project_id: Option<&str>) -> Result<Vec<SessionRecord>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM sessions WHERE (?1 IS NULL OR project_id = ?1)
         ORDER BY created_at DESC, number DESC",
    )?;
    let rows = stmt.query_map([project_id], from_row)?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .context("list sessions")
}

/// Applies `patch` and bumps `updated_at` (and `last_activity_at` when the
/// activity state changes). Returns the updated row.
pub fn update(
    conn: &Connection,
    id: &str,
    patch: &SessionPatch,
    now: DateTime<Utc>,
) -> Result<Option<SessionRecord>> {
    let now = format_time(now);
    conn.execute(
        "UPDATE sessions SET
             display_name        = COALESCE(?2, display_name),
             activity_state      = COALESCE(?3, activity_state),
             is_terminated       = COALESCE(?4, is_terminated),
             provider_session_id = COALESCE(?5, provider_session_id),
             provision_error     = COALESCE(?6, provision_error),
             last_turn_error     = COALESCE(?7, last_turn_error),
             hibernated_at       = CASE WHEN ?9 IS NULL THEN hibernated_at WHEN ?9 THEN ?8 ELSE NULL END,
             last_activity_at    = CASE WHEN ?3 IS NOT NULL AND ?3 != activity_state THEN ?8 ELSE last_activity_at END,
             updated_at          = ?8
         WHERE id = ?1",
        params![
            id,
            patch.display_name,
            patch.activity_state,
            patch.is_terminated,
            patch.provider_session_id,
            patch.provision_error,
            patch.last_turn_error,
            now,
            patch.hibernated,
        ],
    )
    .context("update session")?;
    get(conn, id)
}

/// Reserves the session's next conversation sequence number.
pub fn next_sequence(conn: &Connection, id: &str) -> Result<i64> {
    conn.query_row(
        "UPDATE sessions SET latest_sequence = latest_sequence + 1 WHERE id = ?1 RETURNING latest_sequence",
        [id],
        |r| r.get(0),
    )
    .context("next conversation sequence")
}

/// After a daemon restart no agent process is running. Every session that
/// was live is closed out: one whose agent had opened a conversation becomes
/// idle and hibernated (sending to it resumes that conversation); one that
/// never got that far is marked exited. What was in flight is stopped.
/// Returns the affected sessions.
pub fn close_out_after_restart(
    conn: &Connection,
    now: DateTime<Utc>,
) -> Result<Vec<SessionRecord>> {
    let now = format_time(now);
    let mut ids = Vec::new();
    for sql in [
        "UPDATE sessions SET activity_state = 'idle', hibernated_at = ?1, updated_at = ?1, last_activity_at = ?1
         WHERE is_terminated = 0 AND activity_state != 'exited' AND provider_session_id != ''
         RETURNING id",
        "UPDATE sessions SET activity_state = 'exited', updated_at = ?1, last_activity_at = ?1
         WHERE is_terminated = 0 AND activity_state != 'exited' AND provider_session_id = ''
         RETURNING id",
    ] {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt
            .query_map([&now], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.extend(rows);
    }
    conn.execute(
        "UPDATE conversation_turns SET state = 'interrupted', completed_at = ?1,
             error_message = 'The daemon stopped during this turn.', failure_code = 'DAEMON_RESTARTED'
         WHERE state IN ('queued', 'running')",
        [&now],
    )?;
    conn.execute(
        "UPDATE conversation_messages SET streaming = 0, revision = revision + 1, updated_at = ?1
         WHERE streaming = 1",
        [&now],
    )?;
    conn.execute(
        "UPDATE conversation_activities SET status = 'cancelled', revision = revision + 1, updated_at = ?1
         WHERE status IN ('pending', 'running')",
        [&now],
    )?;
    ids.iter()
        .filter_map(|id| get(conn, id).transpose())
        .collect()
}

fn from_row(row: &Row<'_>) -> rusqlite::Result<SessionRecord> {
    Ok(SessionRecord {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        number: row.get("number")?,
        display_name: row.get("display_name")?,
        display_name_explicit: row.get("display_name_explicit")?,
        harness: row.get("harness")?,
        workspace_path: row.get("workspace_path")?,
        activity_state: row.get("activity_state")?,
        is_terminated: row.get("is_terminated")?,
        provider_session_id: row.get("provider_session_id")?,
        provision_error: row.get("provision_error")?,
        last_turn_error: row.get("last_turn_error")?,
        latest_sequence: row.get("latest_sequence")?,
        created_at: parse_time(&row.get::<_, String>("created_at")?)?,
        updated_at: parse_time(&row.get::<_, String>("updated_at")?)?,
        last_activity_at: parse_time(&row.get::<_, String>("last_activity_at")?)?,
        hibernated_at: row
            .get::<_, Option<String>>("hibernated_at")?
            .as_deref()
            .map(parse_time)
            .transpose()?,
    })
}
