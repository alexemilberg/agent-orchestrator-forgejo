//! Bots and the tasks they hand out. Use inside [`crate::Store::write`] /
//! [`crate::Store::read`].
//!
//! A bot is one lasting chat session (its id is the session's id, its name
//! the session's display name) plus what is kept here. A task is a session of
//! its own that works in the background for a bot.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::{conversation, format_time, parse_time};

/// What became of a task.
pub mod task_state {
    pub const RUNNING: &str = "running";
    pub const COMPLETED: &str = "completed";
    pub const FAILED: &str = "failed";
    /// Ended by the user or the bot; its session is over.
    pub const STOPPED: &str = "stopped";
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotRecord {
    /// Its session's id.
    pub id: String,
    /// What it is for, in a few words.
    pub role: String,
    /// How it should work, in the user's words.
    pub instructions: String,
    pub color: String,
    pub shape: String,
    pub pinned: bool,
    /// The last conversation item the user has seen.
    pub read_sequence: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRecord {
    /// Its session's id.
    pub id: String,
    pub bot_id: String,
    pub title: String,
    pub instructions: String,
    /// The routine (a schedule's id) it is a run of; empty for one the bot started.
    pub routine_id: String,
    /// See [`task_state`].
    pub state: String,
    /// The answer, or why it failed; empty until it ended.
    pub result: String,
    /// When the result was handed to the bot.
    pub delivered_at: Option<DateTime<Utc>>,
    /// How often it was taken up again after the daemon restarted.
    pub resumes: i64,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// One thing a bot remembers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryRecord {
    pub id: i64,
    pub text: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// What a bot's row in a list says of its conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Latest {
    pub role: String,
    pub origin: String,
    pub text: String,
    pub created_at: String,
}

pub fn insert(conn: &Connection, bot: &BotRecord) -> Result<()> {
    conn.execute(
        "INSERT INTO bots (id, role, instructions, color, shape, pinned, read_sequence, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            bot.id,
            bot.role,
            bot.instructions,
            bot.color,
            bot.shape,
            bot.pinned,
            bot.read_sequence,
            format_time(bot.created_at),
        ],
    )
    .context("insert bot")?;
    Ok(())
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<BotRecord>> {
    conn.query_row("SELECT * FROM bots WHERE id = ?1", [id], bot_from_row)
        .optional()
        .context("get bot")
}

/// Every bot, oldest first.
pub fn list(conn: &Connection) -> Result<Vec<BotRecord>> {
    let mut stmt = conn.prepare("SELECT * FROM bots ORDER BY created_at, id")?;
    let rows = stmt.query_map([], bot_from_row)?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .context("list bots")
}

/// Stores every field of `bot` but when it was made.
pub fn update(conn: &Connection, bot: &BotRecord) -> Result<()> {
    conn.execute(
        "UPDATE bots SET role = ?2, instructions = ?3, color = ?4, shape = ?5, pinned = ?6,
             read_sequence = ?7
         WHERE id = ?1",
        params![
            bot.id,
            bot.role,
            bot.instructions,
            bot.color,
            bot.shape,
            bot.pinned,
            bot.read_sequence,
        ],
    )
    .context("update bot")?;
    Ok(())
}

/// Forgets a bot, its tasks and its memory, with all that was said. Their
/// sessions stay, ended and empty.
pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    for session in tasks(conn, id)?.iter().map(|t| t.id.as_str()).chain([id]) {
        conversation::erase(conn, session)?;
        // Those hold its memory; a task's name says what it was about.
        conn.execute(
            "UPDATE sessions SET instructions = '', display_name = '' WHERE id = ?1",
            [session],
        )
        .context("empty the bot's session")?;
    }
    conn.execute("DELETE FROM bot_memories WHERE bot_id = ?1", [id])
        .context("delete the bot's memory")?;
    conn.execute("DELETE FROM bot_plugins WHERE bot_id = ?1", [id])
        .context("delete the bot's plugins")?;
    conn.execute("DELETE FROM bot_grants WHERE bot_id = ?1", [id])
        .context("delete the bot's grants")?;
    conn.execute("DELETE FROM bot_tasks WHERE bot_id = ?1", [id])
        .context("delete the bot's tasks")?;
    conn.execute("DELETE FROM bots WHERE id = ?1", [id])
        .context("delete bot")?;
    Ok(())
}

/// The bot a session belongs to: a bot's own chat, or one of its tasks.
pub fn owner(conn: &Connection, session_id: &str) -> Result<Option<String>> {
    conn.query_row(
        "SELECT id FROM bots WHERE id = ?1
         UNION ALL SELECT bot_id FROM bot_tasks WHERE id = ?1 LIMIT 1",
        [session_id],
        |r| r.get(0),
    )
    .optional()
    .context("the bot a session belongs to")
}

/// The tools a bot may use without asking, by name.
pub fn grants(conn: &Connection, bot_id: &str) -> Result<Vec<(String, DateTime<Utc>)>> {
    let mut stmt =
        conn.prepare("SELECT tool, created_at FROM bot_grants WHERE bot_id = ?1 ORDER BY tool")?;
    let rows = stmt.query_map([bot_id], |r| {
        Ok((r.get(0)?, parse_time(&r.get::<_, String>(1)?)?))
    })?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .context("list a bot's grants")
}

pub fn is_granted(conn: &Connection, bot_id: &str, tool: &str) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM bot_grants WHERE bot_id = ?1 AND tool = ?2)",
        [bot_id, tool],
        |r| r.get(0),
    )
    .context("whether a bot has a grant")
}

pub fn grant(conn: &Connection, bot_id: &str, tool: &str, now: DateTime<Utc>) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO bot_grants (bot_id, tool, created_at) VALUES (?1, ?2, ?3)",
        params![bot_id, tool, format_time(now)],
    )
    .context("grant a bot a tool")?;
    Ok(())
}

/// Whether there was such a grant, now gone.
pub fn revoke(conn: &Connection, bot_id: &str, tool: &str) -> Result<bool> {
    let changed = conn
        .execute(
            "DELETE FROM bot_grants WHERE bot_id = ?1 AND tool = ?2",
            [bot_id, tool],
        )
        .context("revoke a bot's grant")?;
    Ok(changed > 0)
}

/// What a bot remembers, oldest first.
pub fn memories(conn: &Connection, bot_id: &str) -> Result<Vec<MemoryRecord>> {
    let mut stmt = conn.prepare("SELECT * FROM bot_memories WHERE bot_id = ?1 ORDER BY id")?;
    let rows = stmt.query_map([bot_id], |row| {
        Ok(MemoryRecord {
            id: row.get("id")?,
            text: row.get("text")?,
            created_at: parse_time(&row.get::<_, String>("created_at")?)?,
            updated_at: parse_time(&row.get::<_, String>("updated_at")?)?,
        })
    })?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .context("list a bot's memory")
}

/// Returns the new memory's id.
pub fn insert_memory(
    conn: &Connection,
    bot_id: &str,
    text: &str,
    now: DateTime<Utc>,
) -> Result<i64> {
    conn.execute(
        "INSERT INTO bot_memories (bot_id, text, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
        params![bot_id, text, format_time(now)],
    )
    .context("insert a bot's memory")?;
    Ok(conn.last_insert_rowid())
}

/// Whether the bot has a memory `id`, which then says `text`.
pub fn update_memory(
    conn: &Connection,
    bot_id: &str,
    id: i64,
    text: &str,
    now: DateTime<Utc>,
) -> Result<bool> {
    let changed = conn
        .execute(
            "UPDATE bot_memories SET text = ?3, updated_at = ?4 WHERE id = ?2 AND bot_id = ?1",
            params![bot_id, id, text, format_time(now)],
        )
        .context("update a bot's memory")?;
    Ok(changed > 0)
}

/// Whether the bot had a memory `id`, now gone.
pub fn delete_memory(conn: &Connection, bot_id: &str, id: i64) -> Result<bool> {
    let changed = conn
        .execute(
            "DELETE FROM bot_memories WHERE id = ?2 AND bot_id = ?1",
            params![bot_id, id],
        )
        .context("delete a bot's memory")?;
    Ok(changed > 0)
}

/// The newest thing said in a bot's chat by the user or the bot (a task's
/// result is neither), and whether the bot said something after `read`.
pub fn latest(conn: &Connection, id: &str, read: i64) -> Result<(Option<Latest>, bool)> {
    let last = conn
        .query_row(
            "SELECT role, origin, text, created_at FROM conversation_messages
             WHERE session_id = ?1 AND origin != 'task' AND text != ''
             ORDER BY sequence DESC LIMIT 1",
            [id],
            |r| {
                Ok(Latest {
                    role: r.get(0)?,
                    origin: r.get(1)?,
                    text: r.get(2)?,
                    created_at: r.get(3)?,
                })
            },
        )
        .optional()
        .context("a bot's latest message")?;
    let unread = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM conversation_messages
                 WHERE session_id = ?1 AND role = 'assistant' AND sequence > ?2 AND text != '')",
            params![id, read],
            |r| r.get(0),
        )
        .context("whether a bot has unread messages")?;
    Ok((last, unread))
}

pub fn insert_task(conn: &Connection, task: &TaskRecord) -> Result<()> {
    conn.execute(
        "INSERT INTO bot_tasks (id, bot_id, title, instructions, state, result, delivered_at,
             resumes, created_at, finished_at, routine_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            task.id,
            task.bot_id,
            task.title,
            task.instructions,
            task.state,
            task.result,
            task.delivered_at.map(format_time),
            task.resumes,
            format_time(task.created_at),
            task.finished_at.map(format_time),
            task.routine_id,
        ],
    )
    .context("insert bot task")?;
    Ok(())
}

pub fn get_task(conn: &Connection, id: &str) -> Result<Option<TaskRecord>> {
    conn.query_row("SELECT * FROM bot_tasks WHERE id = ?1", [id], task_from_row)
        .optional()
        .context("get bot task")
}

/// Stores the task's state, result, delivery and resumes.
pub fn update_task(conn: &Connection, task: &TaskRecord) -> Result<()> {
    conn.execute(
        "UPDATE bot_tasks SET state = ?2, result = ?3, delivered_at = ?4, resumes = ?5,
             finished_at = ?6
         WHERE id = ?1",
        params![
            task.id,
            task.state,
            task.result,
            task.delivered_at.map(format_time),
            task.resumes,
            task.finished_at.map(format_time),
        ],
    )
    .context("update bot task")?;
    Ok(())
}

/// A task's result that was sent to a bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentResult {
    pub bot_id: String,
    pub text: String,
    pub client_message_id: String,
}

/// The results whose turn in the bot's chat a stopping daemon broke off, the
/// oldest first. Sent again, one has the same client message id with a `+`
/// after it, and is left out here.
pub fn interrupted_results(conn: &Connection) -> Result<Vec<SentResult>> {
    let mut stmt = conn.prepare(
        "SELECT m.session_id, m.text, m.client_message_id
         FROM bots b
         JOIN conversation_messages m ON m.session_id = b.id
         JOIN conversation_turns t ON t.id = m.turn_id
         WHERE m.origin = 'task' AND m.client_message_id != ''
             AND t.failure_code = 'DAEMON_RESTARTED'
             AND NOT EXISTS (SELECT 1 FROM conversation_messages again
                 WHERE again.session_id = m.session_id
                     AND again.client_message_id = m.client_message_id || '+')
         ORDER BY m.session_id, m.sequence",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(SentResult {
            bot_id: r.get(0)?,
            text: r.get(1)?,
            client_message_id: r.get(2)?,
        })
    })?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .context("list the results a restart broke off")
}

/// A bot's tasks, the newest first.
pub fn tasks(conn: &Connection, bot_id: &str) -> Result<Vec<TaskRecord>> {
    query_tasks(
        conn,
        "SELECT * FROM bot_tasks WHERE bot_id = ?1 ORDER BY created_at DESC, id DESC",
        [bot_id],
    )
}

/// A routine's latest run that ended with an answer.
pub fn last_result(conn: &Connection, routine_id: &str) -> Result<Option<TaskRecord>> {
    conn.query_row(
        "SELECT * FROM bot_tasks WHERE routine_id = ?1 AND state = 'completed'
         ORDER BY created_at DESC, id DESC LIMIT 1",
        [routine_id],
        task_from_row,
    )
    .optional()
    .context("a routine's last result")
}

pub fn running_tasks(conn: &Connection, bot_id: &str) -> Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM bot_tasks WHERE bot_id = ?1 AND state = 'running'",
        [bot_id],
        |r| r.get(0),
    )
    .context("count running tasks")
}

/// Every bot's plugins: the bot, the plugin and its settings.
pub fn all_plugins(conn: &Connection) -> Result<Vec<(String, String, String)>> {
    let mut stmt =
        conn.prepare("SELECT bot_id, plugin, settings FROM bot_plugins ORDER BY bot_id, plugin")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .context("list the bots' plugins")
}

/// The bots that have a plugin or ever had one.
pub fn with_plugins_ever(conn: &Connection) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT id FROM bots WHERE had_plugins = 1 ORDER BY id")?;
    let rows = stmt.query_map([], |r| r.get(0))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .context("list the bots that had plugins")
}

/// The settings of a bot's plugin, if it has it.
pub fn plugin(conn: &Connection, bot_id: &str, plugin: &str) -> Result<Option<String>> {
    conn.query_row(
        "SELECT settings FROM bot_plugins WHERE bot_id = ?1 AND plugin = ?2",
        [bot_id, plugin],
        |r| r.get(0),
    )
    .optional()
    .context("a bot's plugin")
}

pub fn put_plugin(
    conn: &Connection,
    bot_id: &str,
    plugin: &str,
    settings: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO bot_plugins (bot_id, plugin, settings, created_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (bot_id, plugin) DO UPDATE SET settings = excluded.settings",
        params![bot_id, plugin, settings, format_time(now)],
    )
    .context("give a bot a plugin")?;
    conn.execute("UPDATE bots SET had_plugins = 1 WHERE id = ?1", [bot_id])
        .context("note that a bot had a plugin")?;
    Ok(())
}

pub fn delete_plugin(conn: &Connection, bot_id: &str, plugin: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM bot_plugins WHERE bot_id = ?1 AND plugin = ?2",
        [bot_id, plugin],
    )
    .context("take a plugin from a bot")?;
    Ok(())
}

/// How many of a bot's tasks wait for the user to say yes or no.
pub fn waiting_tasks(conn: &Connection, bot_id: &str) -> Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM bot_tasks t JOIN sessions s ON s.id = t.id
         WHERE t.bot_id = ?1 AND t.state = 'running' AND s.activity_state = 'waiting_input'",
        [bot_id],
        |r| r.get(0),
    )
    .context("count waiting tasks")
}

/// Tasks still under way, of every bot, and those that ended without their
/// bot being told.
pub fn open_tasks(conn: &Connection) -> Result<Vec<TaskRecord>> {
    query_tasks(
        conn,
        "SELECT * FROM bot_tasks
         WHERE state = 'running' OR (delivered_at IS NULL AND state IN ('completed', 'failed'))
         ORDER BY created_at, id",
        [],
    )
}

fn query_tasks(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<TaskRecord>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params, task_from_row)?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .context("list bot tasks")
}

fn bot_from_row(row: &Row<'_>) -> rusqlite::Result<BotRecord> {
    Ok(BotRecord {
        id: row.get("id")?,
        role: row.get("role")?,
        instructions: row.get("instructions")?,
        color: row.get("color")?,
        shape: row.get("shape")?,
        pinned: row.get("pinned")?,
        read_sequence: row.get("read_sequence")?,
        created_at: parse_time(&row.get::<_, String>("created_at")?)?,
    })
}

fn task_from_row(row: &Row<'_>) -> rusqlite::Result<TaskRecord> {
    let time = |name: &str| -> rusqlite::Result<Option<DateTime<Utc>>> {
        row.get::<_, Option<String>>(name)?
            .as_deref()
            .map(parse_time)
            .transpose()
    };
    Ok(TaskRecord {
        id: row.get("id")?,
        bot_id: row.get("bot_id")?,
        title: row.get("title")?,
        instructions: row.get("instructions")?,
        routine_id: row.get("routine_id")?,
        state: row.get("state")?,
        result: row.get("result")?,
        delivered_at: time("delivered_at")?,
        resumes: row.get("resumes")?,
        created_at: parse_time(&row.get::<_, String>("created_at")?)?,
        finished_at: time("finished_at")?,
    })
}
