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
    /// The chat's git worktree, or the project folder for a chat from before
    /// worktrees. Set to the intended path while the worktree is prepared.
    pub workspace_path: String,
    /// `worktree`, or empty when this chat runs in the project folder.
    pub workspace_kind: String,
    /// `preparing`, `ready`, `removed` or `kept`.
    pub workspace_state: String,
    /// Why the state is what it is: "Preparing the worktree", "uncommitted
    /// changes", "The branch was kept", or a creation error.
    pub workspace_note: String,
    /// `orchestrator/<session id>`, or empty when this chat has no worktree.
    pub branch: String,
    /// The ref the branch started from (`refs/remotes/origin/...` or `refs/heads/...`).
    pub base_ref: String,
    /// The commit `branch` started from. The branch is deleted on cleanup only
    /// while it still points here.
    pub base_sha: String,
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
    /// Set while the user has marked the chat done. Sending it a message
    /// clears it again.
    pub done_at: Option<DateTime<Utc>>,
    /// Set while the chat is marked done: when the daemon ends it for good
    /// (stops the agent, cleans up the worktree). A message clears it.
    pub ends_at: Option<DateTime<Utc>>,
    /// The model the chat runs with, as the agent names it (`opus`, ...);
    /// empty for the agent's default. Chosen by the user, or what the agent
    /// last reported.
    pub model: String,
    /// The agent's permission mode id (`default`, `acceptEdits`, `plan`, ...);
    /// empty for the agent's default.
    pub permission_mode: String,
    /// The agent's settings catalog (ACP `configOptions`, JSON), as last
    /// reported; empty until the agent has started once.
    pub config_options: String,
    /// Tokens in the context window, and its size, as last reported (0: unknown).
    pub context_used: i64,
    pub context_window: i64,
    /// The slash commands the agent offers (normalized ACP
    /// `availableCommands`, JSON), as last reported; empty until it has.
    pub commands: String,
    /// Who the agent is and how it should work (a bot's and its tasks');
    /// empty for a chat.
    pub instructions: String,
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
    /// `Some(true)` marks the chat done (an earlier mark keeps its time),
    /// `Some(false)` reopens it.
    pub done: Option<bool>,
    /// `Some(Some(t))` schedules the chat to end at `t`, `Some(None)` cancels it.
    pub ends_at: Option<Option<DateTime<Utc>>>,
    pub workspace_path: Option<String>,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    pub base_sha: Option<String>,
    pub workspace_kind: Option<String>,
    pub workspace_state: Option<String>,
    pub workspace_note: Option<String>,
    pub model: Option<String>,
    pub permission_mode: Option<String>,
    pub config_options: Option<String>,
    pub context_used: Option<i64>,
    pub context_window: Option<i64>,
    pub instructions: Option<String>,
}

pub fn insert(conn: &Connection, s: &SessionRecord) -> Result<()> {
    conn.execute(
        "INSERT INTO sessions (id, project_id, number, display_name, display_name_explicit, harness,
             workspace_path, branch, base_ref, base_sha, workspace_kind, workspace_state,
             workspace_note, activity_state, is_terminated, provider_session_id, provision_error,
             last_turn_error, latest_sequence, created_at, updated_at, last_activity_at,
             model, permission_mode, config_options, context_used, context_window, commands, commands_at, instructions)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
             ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28,
             CASE WHEN ?28 = '' THEN '' ELSE ?21 END, ?29)",
        params![
            s.id,
            s.project_id,
            s.number,
            s.display_name,
            s.display_name_explicit,
            s.harness,
            s.workspace_path,
            s.branch,
            s.base_ref,
            s.base_sha,
            s.workspace_kind,
            s.workspace_state,
            s.workspace_note,
            s.activity_state,
            s.is_terminated,
            s.provider_session_id,
            s.provision_error,
            s.last_turn_error,
            s.latest_sequence,
            format_time(s.created_at),
            format_time(s.updated_at),
            format_time(s.last_activity_at),
            s.model,
            s.permission_mode,
            s.config_options,
            s.context_used,
            s.context_window,
            s.commands,
            s.instructions,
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

/// Sessions, the one with the latest message first (a chat with no message
/// yet counts from when it was created); all of them or one project's.
pub fn list(conn: &Connection, project_id: Option<&str>) -> Result<Vec<SessionRecord>> {
    let mut stmt = conn.prepare(
        "SELECT * FROM sessions WHERE (?1 IS NULL OR project_id = ?1)
         ORDER BY COALESCE(
                      (SELECT m.created_at FROM conversation_messages m
                        WHERE m.session_id = sessions.id
                        ORDER BY m.sequence DESC LIMIT 1),
                      created_at
                  ) DESC,
                  created_at DESC, number DESC",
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
             workspace_path      = COALESCE(?10, workspace_path),
             branch              = COALESCE(?11, branch),
             base_ref            = COALESCE(?12, base_ref),
             base_sha            = COALESCE(?13, base_sha),
             workspace_kind      = COALESCE(?14, workspace_kind),
             workspace_state     = COALESCE(?15, workspace_state),
             workspace_note      = COALESCE(?16, workspace_note),
             model               = COALESCE(?17, model),
             permission_mode     = COALESCE(?18, permission_mode),
             config_options      = COALESCE(?19, config_options),
             context_used        = COALESCE(?20, context_used),
             context_window      = COALESCE(?21, context_window),
             done_at             = CASE WHEN ?22 IS NULL THEN done_at WHEN ?22 THEN COALESCE(done_at, ?8) ELSE NULL END,
             ends_at             = CASE WHEN ?23 IS NULL THEN ends_at ELSE ?24 END,
             instructions        = COALESCE(?25, instructions),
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
            patch.workspace_path,
            patch.branch,
            patch.base_ref,
            patch.base_sha,
            patch.workspace_kind,
            patch.workspace_state,
            patch.workspace_note,
            patch.model,
            patch.permission_mode,
            patch.config_options,
            patch.context_used,
            patch.context_window,
            patch.done,
            patch.ends_at.map(|_| true),
            patch.ends_at.flatten().map(format_time),
            patch.instructions,
        ],
    )
    .context("update session")?;
    get(conn, id)
}

/// Chats still running whose scheduled end (`ends_at`) is at or before `now`.
pub fn due_to_end(conn: &Connection, now: DateTime<Utc>) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT id FROM sessions WHERE is_terminated = 0 AND ends_at IS NOT NULL AND ends_at <= ?1 ORDER BY ends_at")?;
    let rows = stmt.query_map([format_time(now)], |r| r.get(0))?;
    rows.collect::<rusqlite::Result<Vec<String>>>()
        .context("sessions due to end")
}

/// The settings catalog a `harness` agent reported most recently (JSON, as
/// stored), and whether that was in a coding chat; `None` before any chat with
/// it has started. A coding chat's goes first: plain chats and bots are not
/// offered every permission mode.
pub fn latest_config_options(conn: &Connection, harness: &str) -> Result<Option<(String, bool)>> {
    conn.query_row(
        "SELECT config_options, workspace_kind NOT IN ('chat', 'bot', 'bot_task') AS coding
         FROM sessions WHERE harness = ?1 AND config_options != ''
         ORDER BY coding DESC, updated_at DESC LIMIT 1",
        [harness],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .context("latest config options")
}

/// Records the slash commands the chat's agent reported, and when. Not
/// activity: `updated_at` stays, as nothing the chat shows changed.
pub fn set_commands(conn: &Connection, id: &str, commands: &str, now: DateTime<Utc>) -> Result<()> {
    conn.execute(
        "UPDATE sessions SET commands = ?2, commands_at = ?3 WHERE id = ?1",
        params![id, commands, format_time(now)],
    )
    .context("set session commands")?;
    Ok(())
}

/// The slash commands a `harness` agent reported most recently (JSON, as
/// stored), preferring a chat in `project_id`, whose project skills match;
/// `None` before any chat with it has reported some. Ordered by when the
/// list was reported (`commands_at`), not by other activity in the chat.
/// Rows from before harnesses were recorded (`''`) count as `claude-code`.
pub fn latest_commands(
    conn: &Connection,
    harness: &str,
    project_id: &str,
) -> Result<Option<LatestCommands>> {
    conn.query_row(LATEST_COMMANDS_SQL, [harness, project_id], |r| {
        Ok(LatestCommands {
            commands: r.get(0)?,
            project_id: r.get(1)?,
        })
    })
    .optional()
    .context("latest commands")
}

/// `latest_commands`' query. The harness test is an `IN` list (not an `OR`)
/// so SQLite can look the rows up in `sessions_by_commands` (migration 11).
/// Plain chats, bots and their tasks run without skills, so their list is
/// never offered to a coding chat.
pub(crate) const LATEST_COMMANDS_SQL: &str = "SELECT commands, project_id FROM sessions
     WHERE harness IN (?1, CASE WHEN ?1 = 'claude-code' THEN '' END)
       AND commands != '' AND commands != '[]' AND workspace_kind NOT IN ('chat', 'bot', 'bot_task')
     ORDER BY project_id = ?2 DESC, commands_at DESC LIMIT 1";

/// A list `latest_commands` found, and the project of the chat that reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestCommands {
    pub commands: String,
    pub project_id: String,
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
        branch: row.get("branch")?,
        base_ref: row.get("base_ref")?,
        base_sha: row.get("base_sha")?,
        workspace_kind: row.get("workspace_kind")?,
        workspace_state: row.get("workspace_state")?,
        workspace_note: row.get("workspace_note")?,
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
        done_at: row
            .get::<_, Option<String>>("done_at")?
            .as_deref()
            .map(parse_time)
            .transpose()?,
        ends_at: row
            .get::<_, Option<String>>("ends_at")?
            .as_deref()
            .map(parse_time)
            .transpose()?,
        model: row.get("model")?,
        permission_mode: row.get("permission_mode")?,
        config_options: row.get("config_options")?,
        context_used: row.get("context_used")?,
        context_window: row.get("context_window")?,
        commands: row.get("commands")?,
        instructions: row.get("instructions")?,
    })
}
