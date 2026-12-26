//! A session's conversation: turns, messages and activities. Use inside
//! [`crate::Store::write`] / [`crate::Store::read`]. Every new row takes the
//! session's next `sequence`; in-place changes bump `revision`.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;

use crate::{format_time, parse_time, sessions};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnRecord {
    pub id: String,
    pub session_id: String,
    pub sequence: i64,
    /// `queued`, `running`, `completed`, `interrupted`, `failed` or `cancelled`.
    pub state: String,
    pub prompt: String,
    pub requested_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub error_message: String,
    pub failure_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageRecord {
    pub id: String,
    pub session_id: String,
    pub turn_id: Option<String>,
    pub sequence: i64,
    pub revision: i64,
    /// `user` or `assistant`.
    pub role: String,
    /// `human`, `automation`, `daemon` or `provider`.
    pub origin: String,
    pub text: String,
    pub client_message_id: String,
    pub streaming: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActivityRecord {
    pub id: String,
    pub session_id: String,
    pub turn_id: Option<String>,
    pub sequence: i64,
    pub revision: i64,
    /// `command`, `file_change`, `plan`, `reasoning`, `approval`, `error`, `mcp_tool`, ...
    pub activity_kind: String,
    /// `running`, `completed`, `failed`, `cancelled`, `pending` or `resolved`.
    pub status: String,
    pub summary: String,
    pub detail: Value,
    pub request_id: String,
    pub provider_item_id: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// An image a user's message carries; its data is read on its own
/// ([`get_attachment`]), so a conversation loads without the images.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentRecord {
    pub message_id: String,
    /// Its place among the message's attachments, from 0.
    pub position: i64,
    pub mime_type: String,
}

/// A file a user's message carries. The file itself is in the daemon's
/// attachments folder until the chat ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRecord {
    pub message_id: String,
    pub id: String,
    pub name: String,
    pub size: i64,
}

/// Everything in one session's conversation, each list in `sequence` order
/// (attachments by message, then position).
#[derive(Debug, Clone, Default)]
pub struct Conversation {
    pub turns: Vec<TurnRecord>,
    pub messages: Vec<MessageRecord>,
    pub activities: Vec<ActivityRecord>,
    pub attachments: Vec<AttachmentRecord>,
    pub files: Vec<FileRecord>,
}

// ── Turns ───────────────────────────────────────────────────────────────────

/// A new queued turn with the given id and prompt.
pub fn insert_turn(
    conn: &Connection,
    session_id: &str,
    id: &str,
    prompt: &str,
    now: DateTime<Utc>,
) -> Result<TurnRecord> {
    let sequence = sessions::next_sequence(conn, session_id)?;
    conn.execute(
        "INSERT INTO conversation_turns (id, session_id, sequence, state, prompt, requested_at)
         VALUES (?1, ?2, ?3, 'queued', ?4, ?5)",
        params![id, session_id, sequence, prompt, format_time(now)],
    )
    .context("insert turn")?;
    get_turn(conn, id).map(|t| t.expect("just inserted"))
}

pub fn get_turn(conn: &Connection, id: &str) -> Result<Option<TurnRecord>> {
    conn.query_row(
        "SELECT * FROM conversation_turns WHERE id = ?1",
        [id],
        turn_from_row,
    )
    .optional()
    .context("get turn")
}

pub fn start_turn(conn: &Connection, id: &str, now: DateTime<Utc>) -> Result<()> {
    conn.execute(
        "UPDATE conversation_turns SET state = 'running', started_at = ?2 WHERE id = ?1",
        params![id, format_time(now)],
    )
    .context("start turn")?;
    Ok(())
}

/// Ends a turn: `completed`, `interrupted`, `failed` or `cancelled`.
pub fn finish_turn(
    conn: &Connection,
    id: &str,
    state: &str,
    error_message: &str,
    failure_code: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "UPDATE conversation_turns SET state = ?2, completed_at = ?3, error_message = ?4, failure_code = ?5
         WHERE id = ?1",
        params![id, state, format_time(now), error_message, failure_code],
    )
    .context("finish turn")?;
    Ok(())
}

// ── Messages ────────────────────────────────────────────────────────────────

pub struct NewMessage<'a> {
    pub id: &'a str,
    pub session_id: &'a str,
    pub turn_id: Option<&'a str>,
    pub role: &'a str,
    pub origin: &'a str,
    pub text: &'a str,
    pub client_message_id: &'a str,
    pub streaming: bool,
}

pub fn insert_message(
    conn: &Connection,
    m: NewMessage<'_>,
    now: DateTime<Utc>,
) -> Result<MessageRecord> {
    let sequence = sessions::next_sequence(conn, m.session_id)?;
    let now = format_time(now);
    conn.execute(
        "INSERT INTO conversation_messages
             (id, session_id, turn_id, sequence, role, origin, text, client_message_id, streaming, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
        params![m.id, m.session_id, m.turn_id, sequence, m.role, m.origin, m.text, m.client_message_id, m.streaming, now],
    )
    .context("insert message")?;
    get_message(conn, m.id).map(|r| r.expect("just inserted"))
}

/// What the user wrote in a chat, the newest first.
pub fn said_by_user(conn: &Connection, session_id: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT text FROM conversation_messages
         WHERE session_id = ?1 AND role = 'user' AND origin = 'human' ORDER BY sequence DESC",
    )?;
    let rows = stmt.query_map([session_id], |r| r.get(0))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .context("list what the user wrote")
}

/// Removes everything that was said and done in a chat.
pub fn erase(conn: &Connection, session_id: &str) -> Result<()> {
    // Attachments and files belong to messages, so they go first.
    for table in [
        "conversation_attachments",
        "conversation_files",
        "conversation_activities",
        "conversation_messages",
        "conversation_turns",
    ] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE session_id = ?1"),
            [session_id],
        )
        .with_context(|| format!("empty {table}"))?;
    }
    Ok(())
}

pub fn get_message(conn: &Connection, id: &str) -> Result<Option<MessageRecord>> {
    conn.query_row(
        "SELECT * FROM conversation_messages WHERE id = ?1",
        [id],
        message_from_row,
    )
    .optional()
    .context("get message")
}

/// Appends streamed text to a message.
pub fn append_message_text(
    conn: &Connection,
    id: &str,
    text: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "UPDATE conversation_messages SET text = text || ?2, revision = revision + 1, updated_at = ?3
         WHERE id = ?1",
        params![id, text, format_time(now)],
    )
    .context("append message text")?;
    Ok(())
}

/// Marks a turn's streaming messages complete.
pub fn finish_streaming(conn: &Connection, turn_id: &str, now: DateTime<Utc>) -> Result<()> {
    conn.execute(
        "UPDATE conversation_messages SET streaming = 0, revision = revision + 1, updated_at = ?2
         WHERE turn_id = ?1 AND streaming = 1",
        params![turn_id, format_time(now)],
    )
    .context("finish streaming")?;
    Ok(())
}

/// The message a client already sent with this `clientMessageId`, if any.
pub fn find_by_client_message_id(
    conn: &Connection,
    session_id: &str,
    client_message_id: &str,
) -> Result<Option<MessageRecord>> {
    conn.query_row(
        "SELECT * FROM conversation_messages WHERE session_id = ?1 AND client_message_id = ?2 AND client_message_id != ''",
        params![session_id, client_message_id],
        message_from_row,
    )
    .optional()
    .context("find message by client id")
}

// ── Attachments ─────────────────────────────────────────────────────────────

/// Stores a message's images, in order; `data` is base64.
pub fn insert_attachments(
    conn: &Connection,
    session_id: &str,
    message_id: &str,
    images: &[(&str, &str)],
) -> Result<()> {
    for (position, (mime_type, data)) in images.iter().enumerate() {
        conn.execute(
            "INSERT INTO conversation_attachments (message_id, position, session_id, mime_type, data)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![message_id, position as i64, session_id, mime_type, data],
        )
        .context("insert attachment")?;
    }
    Ok(())
}

pub struct NewFile<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub size: i64,
}

/// Stores which files a message carries, in order.
pub fn insert_files(
    conn: &Connection,
    session_id: &str,
    message_id: &str,
    files: &[NewFile],
) -> Result<()> {
    for (position, file) in files.iter().enumerate() {
        conn.execute(
            "INSERT INTO conversation_files (id, message_id, position, session_id, name, size)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                file.id,
                message_id,
                position as i64,
                session_id,
                file.name,
                file.size
            ],
        )
        .context("insert file")?;
    }
    Ok(())
}

/// One image of a session's message: its MIME type and base64 data.
pub fn get_attachment(
    conn: &Connection,
    session_id: &str,
    message_id: &str,
    position: i64,
) -> Result<Option<(String, String)>> {
    conn.query_row(
        "SELECT mime_type, data FROM conversation_attachments
         WHERE session_id = ?1 AND message_id = ?2 AND position = ?3",
        params![session_id, message_id, position],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .context("get attachment")
}

// ── Activities ──────────────────────────────────────────────────────────────

pub struct NewActivity<'a> {
    pub id: &'a str,
    pub session_id: &'a str,
    pub turn_id: Option<&'a str>,
    pub activity_kind: &'a str,
    pub status: &'a str,
    pub summary: &'a str,
    pub detail: &'a Value,
    pub request_id: &'a str,
    pub provider_item_id: &'a str,
}

pub fn insert_activity(
    conn: &Connection,
    a: NewActivity<'_>,
    now: DateTime<Utc>,
) -> Result<ActivityRecord> {
    let sequence = sessions::next_sequence(conn, a.session_id)?;
    let now = format_time(now);
    conn.execute(
        "INSERT INTO conversation_activities
             (id, session_id, turn_id, sequence, activity_kind, status, summary, detail_json, request_id, provider_item_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
        params![
            a.id, a.session_id, a.turn_id, sequence, a.activity_kind, a.status, a.summary,
            a.detail.to_string(), a.request_id, a.provider_item_id, now
        ],
    )
    .context("insert activity")?;
    get_activity(conn, a.id).map(|r| r.expect("just inserted"))
}

pub fn get_activity(conn: &Connection, id: &str) -> Result<Option<ActivityRecord>> {
    conn.query_row(
        "SELECT * FROM conversation_activities WHERE id = ?1",
        [id],
        activity_from_row,
    )
    .optional()
    .context("get activity")
}

/// Fields to change; `None` leaves a field as it is.
#[derive(Debug, Clone, Default)]
pub struct ActivityPatch {
    pub activity_kind: Option<String>,
    pub status: Option<String>,
    pub summary: Option<String>,
    pub detail: Option<Value>,
}

pub fn update_activity(
    conn: &Connection,
    id: &str,
    patch: &ActivityPatch,
    now: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "UPDATE conversation_activities SET
             activity_kind = COALESCE(?2, activity_kind),
             status        = COALESCE(?3, status),
             summary       = COALESCE(?4, summary),
             detail_json   = COALESCE(?5, detail_json),
             revision      = revision + 1,
             updated_at    = ?6
         WHERE id = ?1",
        params![
            id,
            patch.activity_kind,
            patch.status,
            patch.summary,
            patch.detail.as_ref().map(Value::to_string),
            format_time(now)
        ],
    )
    .context("update activity")?;
    Ok(())
}

/// The activity for a provider item (a tool call id) in a session.
pub fn find_by_provider_item(
    conn: &Connection,
    session_id: &str,
    provider_item_id: &str,
) -> Result<Option<ActivityRecord>> {
    conn.query_row(
        "SELECT * FROM conversation_activities
         WHERE session_id = ?1 AND provider_item_id = ?2 AND provider_item_id != '' AND activity_kind != 'approval'
         ORDER BY sequence DESC LIMIT 1",
        params![session_id, provider_item_id],
        activity_from_row,
    )
    .optional()
    .context("find activity by provider item")
}

/// The approval activity for a request id in a session.
pub fn find_by_request(
    conn: &Connection,
    session_id: &str,
    request_id: &str,
) -> Result<Option<ActivityRecord>> {
    conn.query_row(
        "SELECT * FROM conversation_activities WHERE session_id = ?1 AND request_id = ?2 AND request_id != ''",
        params![session_id, request_id],
        activity_from_row,
    )
    .optional()
    .context("find activity by request")
}

/// Closes a turn's still-open activities: running ones become `status`
/// (`completed` or `cancelled`), pending approvals become `cancelled`.
pub fn close_open_activities(
    conn: &Connection,
    turn_id: &str,
    status: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let now = format_time(now);
    conn.execute(
        "UPDATE conversation_activities SET status = ?2, revision = revision + 1, updated_at = ?3
         WHERE turn_id = ?1 AND status = 'running'",
        params![turn_id, status, now],
    )
    .context("close running activities")?;
    conn.execute(
        "UPDATE conversation_activities SET status = 'cancelled', revision = revision + 1, updated_at = ?2
         WHERE turn_id = ?1 AND status = 'pending'",
        params![turn_id, now],
    )
    .context("cancel pending activities")?;
    Ok(())
}

// ── Reading ─────────────────────────────────────────────────────────────────

pub fn load(conn: &Connection, session_id: &str) -> Result<Conversation> {
    let turns = query(
        conn,
        "SELECT * FROM conversation_turns WHERE session_id = ?1 ORDER BY sequence",
        session_id,
        turn_from_row,
    )?;
    let messages = query(
        conn,
        "SELECT * FROM conversation_messages WHERE session_id = ?1 ORDER BY sequence",
        session_id,
        message_from_row,
    )?;
    let activities = query(
        conn,
        "SELECT * FROM conversation_activities WHERE session_id = ?1 ORDER BY sequence",
        session_id,
        activity_from_row,
    )?;
    let attachments = query(
        conn,
        "SELECT message_id, position, mime_type FROM conversation_attachments
         WHERE session_id = ?1 ORDER BY message_id, position",
        session_id,
        |row| {
            Ok(AttachmentRecord {
                message_id: row.get(0)?,
                position: row.get(1)?,
                mime_type: row.get(2)?,
            })
        },
    )?;
    let files = query(
        conn,
        "SELECT message_id, id, name, size FROM conversation_files
         WHERE session_id = ?1 ORDER BY message_id, position",
        session_id,
        |row| {
            Ok(FileRecord {
                message_id: row.get(0)?,
                id: row.get(1)?,
                name: row.get(2)?,
                size: row.get(3)?,
            })
        },
    )?;
    Ok(Conversation {
        turns,
        messages,
        activities,
        attachments,
        files,
    })
}

fn query<T>(
    conn: &Connection,
    sql: &str,
    session_id: &str,
    map: fn(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([session_id], map)?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .context("load conversation")
}

fn time(row: &Row<'_>, column: &str) -> rusqlite::Result<DateTime<Utc>> {
    parse_time(&row.get::<_, String>(column)?)
}

fn optional_time(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<DateTime<Utc>>> {
    row.get::<_, Option<String>>(column)?
        .as_deref()
        .map(parse_time)
        .transpose()
}

fn turn_from_row(row: &Row<'_>) -> rusqlite::Result<TurnRecord> {
    Ok(TurnRecord {
        id: row.get("id")?,
        session_id: row.get("session_id")?,
        sequence: row.get("sequence")?,
        state: row.get("state")?,
        prompt: row.get("prompt")?,
        requested_at: time(row, "requested_at")?,
        started_at: optional_time(row, "started_at")?,
        completed_at: optional_time(row, "completed_at")?,
        error_message: row.get("error_message")?,
        failure_code: row.get("failure_code")?,
    })
}

fn message_from_row(row: &Row<'_>) -> rusqlite::Result<MessageRecord> {
    Ok(MessageRecord {
        id: row.get("id")?,
        session_id: row.get("session_id")?,
        turn_id: row.get("turn_id")?,
        sequence: row.get("sequence")?,
        revision: row.get("revision")?,
        role: row.get("role")?,
        origin: row.get("origin")?,
        text: row.get("text")?,
        client_message_id: row.get("client_message_id")?,
        streaming: row.get("streaming")?,
        created_at: time(row, "created_at")?,
        updated_at: time(row, "updated_at")?,
    })
}

fn activity_from_row(row: &Row<'_>) -> rusqlite::Result<ActivityRecord> {
    let detail: String = row.get("detail_json")?;
    Ok(ActivityRecord {
        id: row.get("id")?,
        session_id: row.get("session_id")?,
        turn_id: row.get("turn_id")?,
        sequence: row.get("sequence")?,
        revision: row.get("revision")?,
        activity_kind: row.get("activity_kind")?,
        status: row.get("status")?,
        summary: row.get("summary")?,
        detail: serde_json::from_str(&detail).unwrap_or(Value::Null),
        request_id: row.get("request_id")?,
        provider_item_id: row.get("provider_item_id")?,
        created_at: time(row, "created_at")?,
        updated_at: time(row, "updated_at")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{SessionPatch, SessionRecord, activity};
    use crate::{NewEvent, Store};
    use serde_json::json;

    fn session(id: &str, project: &str, number: i64) -> SessionRecord {
        let now = Utc::now();
        SessionRecord {
            id: id.into(),
            project_id: project.into(),
            number,
            display_name: String::new(),
            display_name_explicit: false,
            harness: "claude-code".into(),
            workspace_path: "/repo".into(),
            branch: String::new(),
            base_ref: String::new(),
            base_sha: String::new(),
            workspace_kind: String::new(),
            workspace_state: String::new(),
            workspace_note: String::new(),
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

    #[tokio::test]
    async fn settings_catalog_and_usage_round_trip() {
        let store = Store::open_in_memory().unwrap();
        store
            .write(|c| {
                let mut first = session("p-1", "p", 1);
                first.model = "opus".into();
                first.permission_mode = "plan".into();
                sessions::insert(c, &first)?;
                sessions::insert(c, &session("p-2", "p", 2))?;
                let got = sessions::get(c, "p-1")?.unwrap();
                assert_eq!(
                    (got.model.as_str(), got.permission_mode.as_str()),
                    ("opus", "plan")
                );
                assert_eq!(sessions::latest_config_options(c, "claude-code")?, None);

                let later = Utc::now() + chrono::Duration::seconds(5);
                sessions::update(
                    c,
                    "p-1",
                    &SessionPatch {
                        config_options: Some(r#"[{"id":"model"}]"#.into()),
                        context_used: Some(52_000),
                        context_window: Some(200_000),
                        ..Default::default()
                    },
                    Utc::now(),
                )?;
                sessions::update(
                    c,
                    "p-2",
                    &SessionPatch {
                        config_options: Some(r#"[{"id":"newer"}]"#.into()),
                        model: Some("haiku".into()),
                        ..Default::default()
                    },
                    later,
                )?;
                let got = sessions::get(c, "p-1")?.unwrap();
                assert_eq!((got.context_used, got.context_window), (52_000, 200_000));
                assert_eq!(got.model, "opus", "untouched by another chat");
                assert_eq!(
                    sessions::latest_config_options(c, "claude-code")?,
                    Some((r#"[{"id":"newer"}]"#.into(), true)),
                    "the most recently updated chat's catalog"
                );
                // A bot's is only for when there is no other.
                let kind = |id: &str, kind: &str| {
                    c.execute(
                        "UPDATE sessions SET workspace_kind = ?2 WHERE id = ?1",
                        [id, kind],
                    )
                };
                kind("p-2", "bot")?;
                assert_eq!(
                    sessions::latest_config_options(c, "claude-code")?,
                    Some((r#"[{"id":"model"}]"#.into(), true))
                );
                kind("p-1", "chat")?;
                assert_eq!(
                    sessions::latest_config_options(c, "claude-code")?,
                    Some((r#"[{"id":"newer"}]"#.into(), false))
                );
                assert_eq!(sessions::latest_config_options(c, "codex")?, None);
                Ok(((), Vec::<NewEvent>::new()))
            })
            .await
            .unwrap();
    }

    /// Just the list `latest_commands` finds.
    fn latest_list(c: &Connection, harness: &str, project: &str) -> anyhow::Result<Option<String>> {
        Ok(sessions::latest_commands(c, harness, project)?.map(|l| l.commands))
    }

    #[tokio::test]
    async fn latest_commands_prefer_the_same_project() {
        let store = Store::open_in_memory().unwrap();
        store
            .write(|c| {
                sessions::insert(c, &session("p-1", "p", 1))?;
                sessions::insert(c, &session("q-1", "q", 1))?;
                assert_eq!(latest_list(c, "claude-code", "p")?, None);
                let before = sessions::get(c, "p-1")?.unwrap().updated_at;
                sessions::set_commands(c, "p-1", r#"[{"name":"p"}]"#, Utc::now())?;
                let got = sessions::get(c, "p-1")?.unwrap();
                assert_eq!(got.commands, r#"[{"name":"p"}]"#);
                assert_eq!(got.updated_at, before, "not activity");
                let later = Utc::now() + chrono::Duration::seconds(5);
                sessions::set_commands(c, "q-1", r#"[{"name":"q"}]"#, later)?;
                assert_eq!(
                    latest_list(c, "claude-code", "p")?.as_deref(),
                    Some(r#"[{"name":"p"}]"#),
                    "the project's own, though older"
                );
                assert_eq!(
                    latest_list(c, "claude-code", "other")?.as_deref(),
                    Some(r#"[{"name":"q"}]"#),
                    "else the newest"
                );
                assert_eq!(
                    sessions::latest_commands(c, "claude-code", "other")?.map(|l| l.project_id),
                    Some("q".to_string()),
                    "and which project it came from"
                );
                // Other activity later in p-1 does not make its list the newer one.
                let rename = SessionPatch {
                    display_name: Some("renamed".into()),
                    ..Default::default()
                };
                let latest = Utc::now() + chrono::Duration::seconds(10);
                sessions::update(c, "p-1", &rename, latest)?;
                assert_eq!(
                    latest_list(c, "claude-code", "other")?.as_deref(),
                    Some(r#"[{"name":"q"}]"#),
                    "ordered by when the list was reported"
                );
                // An empty list is never the one offered.
                sessions::set_commands(c, "q-1", "[]", latest)?;
                assert_eq!(
                    latest_list(c, "claude-code", "other")?.as_deref(),
                    Some(r#"[{"name":"p"}]"#)
                );
                assert_eq!(latest_list(c, "cursor", "p")?, None);
                // A row from before harnesses were recorded is Claude Code's.
                let mut old = session("r-1", "r", 1);
                old.harness = String::new();
                old.commands = r#"[{"name":"old"}]"#.into();
                old.updated_at = latest + chrono::Duration::seconds(5);
                sessions::insert(c, &old)?;
                assert_eq!(
                    latest_list(c, "claude-code", "r")?.as_deref(),
                    Some(r#"[{"name":"old"}]"#)
                );
                // Inserted with a list, it is dated like one reported then.
                assert_eq!(
                    latest_list(c, "claude-code", "other")?.as_deref(),
                    Some(r#"[{"name":"old"}]"#)
                );
                assert_eq!(latest_list(c, "cursor", "r")?, None);
                Ok(((), Vec::<NewEvent>::new()))
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_conversation_round_trip() {
        let store = Store::open_in_memory().unwrap();
        let (conv, events) = store
            .write(|c| {
                assert_eq!(sessions::next_number(c, "p")?, 1);
                sessions::insert(c, &session("p-1", "p", 1))?;
                assert_eq!(sessions::next_number(c, "p")?, 2);
                assert_eq!(sessions::next_number(c, "other")?, 1);
                let now = Utc::now();
                let turn = insert_turn(c, "p-1", "t1", "hello", now)?;
                assert_eq!(turn.sequence, 1);
                assert_eq!(turn.state, "queued");
                insert_message(
                    c,
                    NewMessage {
                        id: "m1",
                        session_id: "p-1",
                        turn_id: Some("t1"),
                        role: "user",
                        origin: "human",
                        text: "hello",
                        client_message_id: "c1",
                        streaming: false,
                    },
                    now,
                )?;
                insert_attachments(
                    c,
                    "p-1",
                    "m1",
                    &[("image/png", "iVBORw0="), ("image/jpeg", "/9j/")],
                )?;
                assert_eq!(
                    get_attachment(c, "p-1", "m1", 1)?,
                    Some(("image/jpeg".to_string(), "/9j/".to_string()))
                );
                assert_eq!(
                    get_attachment(c, "other", "m1", 0)?,
                    None,
                    "another chat's message"
                );
                assert_eq!(get_attachment(c, "p-1", "m1", 2)?, None);
                start_turn(c, "t1", now)?;
                let reply = insert_message(
                    c,
                    NewMessage {
                        id: "m2",
                        session_id: "p-1",
                        turn_id: Some("t1"),
                        role: "assistant",
                        origin: "provider",
                        text: "Hi",
                        client_message_id: "",
                        streaming: true,
                    },
                    now,
                )?;
                assert_eq!(reply.revision, 1);
                append_message_text(c, "m2", " there", now)?;
                insert_activity(
                    c,
                    NewActivity {
                        id: "a1",
                        session_id: "p-1",
                        turn_id: Some("t1"),
                        activity_kind: "command",
                        status: "running",
                        summary: "ls",
                        detail: &json!({}),
                        request_id: "",
                        provider_item_id: "tool-1",
                    },
                    now,
                )?;
                insert_activity(
                    c,
                    NewActivity {
                        id: "a2",
                        session_id: "p-1",
                        turn_id: Some("t1"),
                        activity_kind: "approval",
                        status: "pending",
                        summary: "Run ls?",
                        detail: &json!({"options": []}),
                        request_id: "req-1",
                        provider_item_id: "tool-1",
                    },
                    now,
                )?;
                assert_eq!(
                    find_by_provider_item(c, "p-1", "tool-1")?.unwrap().id,
                    "a1",
                    "approvals are not tool calls"
                );
                assert_eq!(find_by_request(c, "p-1", "req-1")?.unwrap().id, "a2");
                assert!(find_by_client_message_id(c, "p-1", "c1")?.is_some());
                assert!(find_by_client_message_id(c, "p-1", "")?.is_none());
                update_activity(
                    c,
                    "a1",
                    &ActivityPatch {
                        summary: Some("ls -la".into()),
                        ..Default::default()
                    },
                    now,
                )?;
                finish_streaming(c, "t1", now)?;
                close_open_activities(c, "t1", "completed", now)?;
                finish_turn(c, "t1", "completed", "", "", now)?;
                let event = NewEvent {
                    project_id: "p".into(),
                    session_id: Some("p-1".into()),
                    event_type: "session_updated",
                    payload: json!({}),
                };
                Ok((load(c, "p-1")?, vec![event]))
            })
            .await
            .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].session_id.as_deref(), Some("p-1"));

        let seqs: Vec<i64> = conv
            .turns
            .iter()
            .map(|t| t.sequence)
            .chain(conv.messages.iter().map(|m| m.sequence))
            .chain(conv.activities.iter().map(|a| a.sequence))
            .collect();
        assert_eq!(
            seqs,
            vec![1, 2, 3, 4, 5],
            "one sequence across the conversation"
        );
        assert_eq!(conv.turns[0].state, "completed");
        assert!(conv.turns[0].started_at.is_some() && conv.turns[0].completed_at.is_some());
        assert_eq!(conv.messages[1].text, "Hi there");
        assert!(!conv.messages[1].streaming);
        assert_eq!(conv.messages[1].revision, 3);
        assert_eq!(conv.activities[0].summary, "ls -la");
        assert_eq!(conv.activities[0].status, "completed");
        assert_eq!(
            conv.activities[1].status, "cancelled",
            "an unanswered approval is cancelled"
        );
        assert_eq!(conv.activities[1].detail, json!({"options": []}));
        let attachments: Vec<(&str, i64, &str)> = conv
            .attachments
            .iter()
            .map(|a| (a.message_id.as_str(), a.position, a.mime_type.as_str()))
            .collect();
        assert_eq!(
            attachments,
            vec![("m1", 0, "image/png"), ("m1", 1, "image/jpeg")]
        );
    }

    #[tokio::test]
    async fn sessions_list_by_latest_message() {
        let store = Store::open_in_memory().unwrap();
        let (order, _) = store
            .write(|c| {
                let start = Utc::now();
                let at = |s: i64| start + chrono::Duration::seconds(s);
                // Created oldest to newest: old, mid, new.
                for (id, n, s) in [("p-1", 1, 0), ("p-2", 2, 10), ("p-3", 3, 20)] {
                    let mut chat = session(id, "p", n);
                    chat.created_at = at(s);
                    sessions::insert(c, &chat)?;
                }
                // The oldest chat was written in last; the middle one earlier on.
                for (id, session_id, s) in [("m1", "p-2", 15), ("m2", "p-1", 30)] {
                    insert_message(
                        c,
                        NewMessage {
                            id,
                            session_id,
                            turn_id: None,
                            role: "user",
                            origin: "human",
                            text: "hi",
                            client_message_id: "",
                            streaming: false,
                        },
                        at(s),
                    )?;
                }
                let ids: Vec<String> = sessions::list(c, Some("p"))?
                    .into_iter()
                    .map(|s| s.id)
                    .collect();
                Ok((ids, Vec::<NewEvent>::new()))
            })
            .await
            .unwrap();
        assert_eq!(
            order,
            ["p-1", "p-3", "p-2"],
            "latest message first; a chat without one counts from its creation"
        );
    }

    #[tokio::test]
    async fn scheduled_ends_come_due_and_can_be_called_off() {
        let store = Store::open_in_memory().unwrap();
        let now = Utc::now();
        let hour = chrono::TimeDelta::hours(1);
        let schedule = |at: Option<DateTime<Utc>>| SessionPatch {
            ends_at: Some(at),
            ..Default::default()
        };
        let (due, _) = store
            .write(move |c| {
                for (id, n) in [("p-1", 1), ("p-2", 2), ("p-3", 3), ("p-4", 4)] {
                    sessions::insert(c, &session(id, "p", n))?;
                }
                // Due an hour ago, due in an hour, called off, and due but already ended.
                let p1 = sessions::update(c, "p-1", &schedule(Some(now - hour)), now)?.unwrap();
                assert_eq!(
                    p1.ends_at.map(|t| t.timestamp_micros()),
                    Some((now - hour).timestamp_micros())
                );
                sessions::update(c, "p-2", &schedule(Some(now + hour)), now)?;
                sessions::update(c, "p-3", &schedule(Some(now - hour)), now)?;
                let p3 = sessions::update(c, "p-3", &schedule(None), now)?.unwrap();
                assert!(p3.ends_at.is_none());
                sessions::update(c, "p-4", &schedule(Some(now - hour)), now)?;
                sessions::update(
                    c,
                    "p-4",
                    &SessionPatch {
                        is_terminated: Some(true),
                        ..Default::default()
                    },
                    now,
                )?;
                // A patch that does not mention it leaves the schedule alone.
                let p2 = sessions::update(
                    c,
                    "p-2",
                    &SessionPatch {
                        display_name: Some("x".into()),
                        ..Default::default()
                    },
                    now,
                )?
                .unwrap();
                assert!(p2.ends_at.is_some());
                Ok((sessions::due_to_end(c, now)?, vec![]))
            })
            .await
            .unwrap();
        assert_eq!(due, ["p-1"]);
        let later = store
            .read(move |c| sessions::due_to_end(c, now + hour * 2))
            .await
            .unwrap();
        assert_eq!(later, ["p-1", "p-2"]);
    }

    #[tokio::test]
    async fn sessions_list_update_and_restart_close_out() {
        let store = Store::open_in_memory().unwrap();
        store
            .write(|c| {
                sessions::insert(c, &session("p-1", "p", 1))?;
                sessions::insert(c, &session("p-2", "p", 2))?;
                sessions::insert(c, &session("q-1", "q", 1))?;
                let now = Utc::now();
                insert_turn(c, "p-2", "t1", "x", now)?;
                start_turn(c, "t1", now)?;
                insert_message(
                    c,
                    NewMessage {
                        id: "m1",
                        session_id: "p-2",
                        turn_id: Some("t1"),
                        role: "assistant",
                        origin: "provider",
                        text: "…",
                        client_message_id: "",
                        streaming: true,
                    },
                    now,
                )?;
                let updated = sessions::update(
                    c,
                    "p-1",
                    &SessionPatch {
                        is_terminated: Some(true),
                        activity_state: Some(activity::EXITED.into()),
                        ..Default::default()
                    },
                    now,
                )?
                .unwrap();
                assert!(updated.is_terminated);
                sessions::update(
                    c,
                    "p-2",
                    &SessionPatch {
                        activity_state: Some(activity::ACTIVE.into()),
                        display_name: Some("Fix".into()),
                        provider_session_id: Some("prov-2".into()),
                        ..Default::default()
                    },
                    now,
                )?;
                Ok(((), vec![]))
            })
            .await
            .unwrap();

        let (p, all) = store
            .read(|c| Ok((sessions::list(c, Some("p"))?, sessions::list(c, None)?)))
            .await
            .unwrap();
        assert_eq!(
            p.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["p-2", "p-1"],
            "newest first"
        );
        assert_eq!(all.len(), 3);
        assert_eq!(p[0].display_name, "Fix");

        let (closed, _) = store
            .write(|c| Ok((sessions::close_out_after_restart(c, Utc::now())?, vec![])))
            .await
            .unwrap();
        let mut ids: Vec<_> = closed.iter().map(|s| s.id.clone()).collect();
        ids.sort();
        assert_eq!(ids, ["p-2", "q-1"], "terminated sessions are left alone");
        let p2 = closed.iter().find(|s| s.id == "p-2").unwrap();
        assert_eq!(
            p2.activity_state,
            activity::IDLE,
            "a chat with an agent conversation can be resumed"
        );
        assert!(p2.hibernated_at.is_some());
        let q1 = closed.iter().find(|s| s.id == "q-1").unwrap();
        assert_eq!(
            q1.activity_state,
            activity::EXITED,
            "a chat whose agent never started cannot"
        );
        assert!(q1.hibernated_at.is_none());

        // Clearing the mark.
        let (cleared, _) = store
            .write(|c| {
                let s = sessions::update(
                    c,
                    "p-2",
                    &SessionPatch {
                        hibernated: Some(false),
                        ..Default::default()
                    },
                    Utc::now(),
                )?;
                Ok((s.unwrap(), vec![]))
            })
            .await
            .unwrap();
        assert!(cleared.hibernated_at.is_none());
        assert_eq!(cleared.display_name, "Fix", "other fields are kept");

        let conv = store.read(|c| load(c, "p-2")).await.unwrap();
        assert_eq!(conv.turns[0].state, "interrupted");
        assert_eq!(conv.turns[0].failure_code, "DAEMON_RESTARTED");
        assert!(!conv.messages[0].streaming);
    }
}
