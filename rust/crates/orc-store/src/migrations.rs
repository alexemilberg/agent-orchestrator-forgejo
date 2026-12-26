//! Schema migrations, tracked in SQLite's `user_version`.
//!
//! Each entry runs once, in order, inside its own transaction. Never edit or
//! reorder a released entry; append a new one.

use anyhow::{Context, Result, bail};
use rusqlite::Connection;

const MIGRATIONS: &[&str] = &[
    // 1: projects and the change log.
    r#"
    CREATE TABLE projects (
        id              TEXT PRIMARY KEY,
        path            TEXT NOT NULL,
        display_name    TEXT NOT NULL,
        kind            TEXT NOT NULL DEFAULT 'single_repo',
        repo_origin_url TEXT NOT NULL DEFAULT '',
        -- Explicit session prefix; empty means derived from the id.
        session_prefix  TEXT NOT NULL DEFAULT '',
        registered_at   TEXT NOT NULL,
        -- Set when the project is removed. Rows are kept: a project's history
        -- outlives its registration, and its session prefix stays reserved.
        archived_at     TEXT
    );

    CREATE TABLE change_log (
        seq         INTEGER PRIMARY KEY AUTOINCREMENT,
        project_id  TEXT NOT NULL DEFAULT '',
        session_id  TEXT,
        event_type  TEXT NOT NULL,
        payload     TEXT NOT NULL,
        created_at  TEXT NOT NULL
    );
    "#,
    // 2: chat sessions and their conversation (one conversation per session,
    // its id is the session id). `sequence` orders a session's turns,
    // messages and activities together; `revision` counts in-place changes
    // such as streamed text.
    r#"
    CREATE TABLE sessions (
        id                    TEXT PRIMARY KEY,
        project_id            TEXT NOT NULL,
        -- The per-project counter behind the id (<sessionPrefix>-<number>).
        number                INTEGER NOT NULL,
        display_name          TEXT NOT NULL DEFAULT '',
        display_name_explicit INTEGER NOT NULL DEFAULT 0,
        harness               TEXT NOT NULL,
        workspace_path        TEXT NOT NULL,
        -- starting | active | idle | waiting_input | exited
        activity_state        TEXT NOT NULL,
        is_terminated         INTEGER NOT NULL DEFAULT 0,
        provider_session_id   TEXT NOT NULL DEFAULT '',
        provision_error       TEXT NOT NULL DEFAULT '',
        last_turn_error       TEXT NOT NULL DEFAULT '',
        latest_sequence       INTEGER NOT NULL DEFAULT 0,
        created_at            TEXT NOT NULL,
        updated_at            TEXT NOT NULL,
        last_activity_at      TEXT NOT NULL
    );
    CREATE INDEX sessions_by_project ON sessions (project_id, number);

    CREATE TABLE conversation_turns (
        id            TEXT PRIMARY KEY,
        session_id    TEXT NOT NULL REFERENCES sessions (id),
        sequence      INTEGER NOT NULL,
        -- queued | running | completed | interrupted | failed | cancelled
        state         TEXT NOT NULL,
        prompt        TEXT NOT NULL,
        requested_at  TEXT NOT NULL,
        started_at    TEXT,
        completed_at  TEXT,
        error_message TEXT NOT NULL DEFAULT '',
        failure_code  TEXT NOT NULL DEFAULT ''
    );
    CREATE INDEX conversation_turns_by_session ON conversation_turns (session_id, sequence);

    CREATE TABLE conversation_messages (
        id                TEXT PRIMARY KEY,
        session_id        TEXT NOT NULL REFERENCES sessions (id),
        turn_id           TEXT,
        sequence          INTEGER NOT NULL,
        revision          INTEGER NOT NULL DEFAULT 1,
        role              TEXT NOT NULL,
        origin            TEXT NOT NULL,
        text              TEXT NOT NULL,
        client_message_id TEXT NOT NULL DEFAULT '',
        streaming         INTEGER NOT NULL DEFAULT 0,
        created_at        TEXT NOT NULL,
        updated_at        TEXT NOT NULL
    );
    CREATE INDEX conversation_messages_by_session ON conversation_messages (session_id, sequence);

    CREATE TABLE conversation_activities (
        id               TEXT PRIMARY KEY,
        session_id       TEXT NOT NULL REFERENCES sessions (id),
        turn_id          TEXT,
        sequence         INTEGER NOT NULL,
        revision         INTEGER NOT NULL DEFAULT 1,
        activity_kind    TEXT NOT NULL,
        status           TEXT NOT NULL,
        summary          TEXT NOT NULL,
        detail_json      TEXT NOT NULL DEFAULT '{}',
        request_id       TEXT NOT NULL DEFAULT '',
        provider_item_id TEXT NOT NULL DEFAULT '',
        created_at       TEXT NOT NULL,
        updated_at       TEXT NOT NULL
    );
    CREATE INDEX conversation_activities_by_session ON conversation_activities (session_id, sequence);
    "#,
    // 3: chats whose agent was stopped (a daemon restart) but can be resumed.
    r#"
    ALTER TABLE sessions ADD COLUMN hibernated_at TEXT;
    "#,
    // 4: the git worktree a chat works in, and the commit its branch started from.
    r#"
    ALTER TABLE sessions ADD COLUMN branch TEXT NOT NULL DEFAULT '';
    ALTER TABLE sessions ADD COLUMN base_ref TEXT NOT NULL DEFAULT '';
    ALTER TABLE sessions ADD COLUMN base_sha TEXT NOT NULL DEFAULT '';
    "#,
    // 5: what the chat's workspace is, and what removing it did.
    // state: preparing | ready | removed | kept. note explains preparing,
    // a kept worktree, or a branch that was left behind.
    r#"
    ALTER TABLE sessions ADD COLUMN workspace_kind TEXT NOT NULL DEFAULT '';
    ALTER TABLE sessions ADD COLUMN workspace_state TEXT NOT NULL DEFAULT '';
    ALTER TABLE sessions ADD COLUMN workspace_note TEXT NOT NULL DEFAULT '';
    "#,
    // 6: the chat's model and permission mode, the agent's settings catalog
    // (ACP configOptions as JSON), and how full its context window is.
    r#"
    ALTER TABLE sessions ADD COLUMN model TEXT NOT NULL DEFAULT '';
    ALTER TABLE sessions ADD COLUMN permission_mode TEXT NOT NULL DEFAULT '';
    ALTER TABLE sessions ADD COLUMN config_options TEXT NOT NULL DEFAULT '';
    ALTER TABLE sessions ADD COLUMN context_used INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE sessions ADD COLUMN context_window INTEGER NOT NULL DEFAULT 0;
    "#,
    // 7: OpenCode's permission modes are the agents orc adds to its config,
    // now named orc-default, orc-accept-edits, orc-auto and orc-bypass. Moves
    // OpenCode chats' saved mode, and their settings catalog, to those names.
    r#"
    UPDATE sessions
    SET permission_mode = 'orc-' || substr(permission_mode, 4)
    WHERE harness = 'opencode'
      AND permission_mode IN ('ao-default', 'ao-accept-edits', 'ao-auto', 'ao-bypass');
    UPDATE sessions
    SET config_options =
        replace(replace(replace(replace(config_options,
            '"ao-default"', '"orc-default"'),
            '"ao-accept-edits"', '"orc-accept-edits"'),
            '"ao-auto"', '"orc-auto"'),
            '"ao-bypass"', '"orc-bypass"')
    WHERE harness = 'opencode';
    "#,
    // 8: the slash commands (and skills) the chat's agent offers, as it last
    // reported them (ACP availableCommands, normalized, as JSON).
    r#"
    ALTER TABLE sessions ADD COLUMN commands TEXT NOT NULL DEFAULT '';
    "#,
    // 9: when the chat's agent last reported its slash commands, so a new
    // chat is offered the newest list rather than the most active chat's.
    r#"
    ALTER TABLE sessions ADD COLUMN commands_at TEXT NOT NULL DEFAULT '';
    UPDATE sessions SET commands_at = updated_at WHERE commands != '';
    "#,
    // 10: the images a user's message carries (pasted screenshots), in order.
    // `data` is the image, base64-encoded, as the agent is sent it.
    r#"
    CREATE TABLE conversation_attachments (
        message_id  TEXT NOT NULL REFERENCES conversation_messages (id),
        position    INTEGER NOT NULL,
        session_id  TEXT NOT NULL REFERENCES sessions (id),
        mime_type   TEXT NOT NULL,
        data        TEXT NOT NULL,
        PRIMARY KEY (message_id, position)
    );
    CREATE INDEX conversation_attachments_by_session ON conversation_attachments (session_id);
    "#,
    // 11: `latest_commands` looks up only the agent's own chats, not every
    // chat there is (it still sorts those, same project first); a test
    // checks SQLite's plan uses it.
    r#"
    CREATE INDEX sessions_by_commands ON sessions (harness, commands_at);
    "#,
    // 12: when the user marked the chat done; NULL while it is open.
    r#"
    ALTER TABLE sessions ADD COLUMN done_at TEXT;
    "#,
    // 13: per-device API tokens for a daemon other computers reach. Only a
    // SHA-256 of each token is kept; the token itself is shown once.
    r#"
    CREATE TABLE device_tokens (
        id            TEXT PRIMARY KEY,
        name          TEXT NOT NULL UNIQUE,
        token_hash    TEXT NOT NULL UNIQUE,
        created_at    TEXT NOT NULL,
        last_used_at  TEXT
    );
    "#,
    // 14: when a chat marked done ends for good (the agent stops and the
    // worktree is cleaned up); NULL unless an end is scheduled.
    r#"
    ALTER TABLE sessions ADD COLUMN ends_at TEXT;
    "#,
    // 15: scheduled prompts. Each fires on a cron expression (in its
    // timezone) or once at `run_at`, either starting a new chat or sending
    // the prompt to `session_id`. `next_run_at` is NULL once a schedule has
    // nothing left to run; every firing (or skip) is a `schedule_runs` row.
    r#"
    CREATE TABLE schedules (
        id               TEXT PRIMARY KEY,
        project_id       TEXT NOT NULL,
        name             TEXT NOT NULL,
        prompt           TEXT NOT NULL,
        harness          TEXT NOT NULL DEFAULT '',
        model            TEXT NOT NULL DEFAULT '',
        permission_mode  TEXT NOT NULL DEFAULT '',
        plan_mode        INTEGER NOT NULL DEFAULT 0,
        cron             TEXT,
        run_at           TEXT,
        timezone         TEXT NOT NULL DEFAULT 'UTC',
        session_id       TEXT,
        enabled          INTEGER NOT NULL DEFAULT 1,
        next_run_at      TEXT,
        last_run_at      TEXT,
        created_at       TEXT NOT NULL,
        updated_at       TEXT NOT NULL
    );
    CREATE INDEX schedules_by_next_run ON schedules (enabled, next_run_at);

    CREATE TABLE schedule_runs (
        id           INTEGER PRIMARY KEY AUTOINCREMENT,
        schedule_id  TEXT NOT NULL REFERENCES schedules (id) ON DELETE CASCADE,
        -- started | skipped | failed
        status       TEXT NOT NULL,
        session_id   TEXT,
        -- When the run was due, and when it was handled.
        due_at       TEXT NOT NULL,
        fired_at     TEXT NOT NULL,
        note         TEXT NOT NULL DEFAULT ''
    );
    CREATE INDEX schedule_runs_by_schedule ON schedule_runs (schedule_id, id);
    "#,
    // 16: the files a user's message carries, in order. Only their names and
    // sizes: the files are in the daemon's attachments folder.
    r#"
    CREATE TABLE conversation_files (
        id          TEXT PRIMARY KEY,
        message_id  TEXT NOT NULL REFERENCES conversation_messages (id),
        position    INTEGER NOT NULL,
        session_id  TEXT NOT NULL REFERENCES sessions (id),
        name        TEXT NOT NULL,
        size        INTEGER NOT NULL
    );
    CREATE INDEX conversation_files_by_session ON conversation_files (session_id);
    "#,
    // 17: the pull requests attached to a chat, on whichever code host
    // (`provider`). `summary` is what the host last said, as JSON. A detached
    // one keeps its row, so finding it by its branch does not attach it again.
    r#"
    CREATE TABLE session_pull_requests (
        session_id   TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
        url          TEXT NOT NULL,
        provider     TEXT NOT NULL,
        -- branch (found by orc) | manual (attached by the user)
        source       TEXT NOT NULL,
        summary      TEXT NOT NULL,
        observed_at  TEXT NOT NULL,
        attached_at  TEXT NOT NULL,
        detached_at  TEXT,
        PRIMARY KEY (session_id, url)
    );
    "#,
    // 18: bots and the tasks they hand out. Both are sessions; `id` is the
    // session's. `sessions.instructions` is what a session's agent is told
    // about who it is, beside its profile's own prompt.
    r#"
    ALTER TABLE sessions ADD COLUMN instructions TEXT NOT NULL DEFAULT '';
    CREATE TABLE bots (
        id             TEXT PRIMARY KEY REFERENCES sessions (id) ON DELETE CASCADE,
        role           TEXT NOT NULL,
        instructions   TEXT NOT NULL,
        color          TEXT NOT NULL,
        shape          TEXT NOT NULL,
        pinned         INTEGER NOT NULL DEFAULT 0,
        read_sequence  INTEGER NOT NULL DEFAULT 0,
        created_at     TEXT NOT NULL
    );
    CREATE TABLE bot_tasks (
        id            TEXT PRIMARY KEY REFERENCES sessions (id) ON DELETE CASCADE,
        bot_id        TEXT NOT NULL REFERENCES bots (id) ON DELETE CASCADE,
        title         TEXT NOT NULL,
        instructions  TEXT NOT NULL,
        -- running | completed | failed | stopped
        state         TEXT NOT NULL,
        result        TEXT NOT NULL DEFAULT '',
        delivered_at  TEXT,
        resumes       INTEGER NOT NULL DEFAULT 0,
        created_at    TEXT NOT NULL,
        finished_at   TEXT
    );
    CREATE INDEX bot_tasks_by_bot ON bot_tasks (bot_id, created_at);
    "#,
    // 19: the routine (a schedule of a bot's) a task is a run of; empty for
    // a task the bot started.
    r#"
    ALTER TABLE bot_tasks ADD COLUMN routine_id TEXT NOT NULL DEFAULT '';
    CREATE INDEX bot_tasks_by_routine ON bot_tasks (routine_id, created_at);
    "#,
    // 20: what a bot remembers, one thing a row.
    r#"
    CREATE TABLE bot_memories (
        id          INTEGER PRIMARY KEY AUTOINCREMENT,
        bot_id      TEXT NOT NULL,
        text        TEXT NOT NULL,
        created_at  TEXT NOT NULL,
        updated_at  TEXT NOT NULL
    );
    CREATE INDEX bot_memories_by_bot ON bot_memories (bot_id, id);
    "#,
    // 21: the tools the user lets a bot (and its tasks) use without asking.
    r#"
    CREATE TABLE bot_grants (
        bot_id      TEXT NOT NULL,
        tool        TEXT NOT NULL,
        created_at  TEXT NOT NULL,
        PRIMARY KEY (bot_id, tool)
    );
    "#,
    // 22: the plugins a bot has, with what the user filled in for each (JSON).
    r#"
    CREATE TABLE bot_plugins (
        bot_id      TEXT NOT NULL,
        plugin      TEXT NOT NULL,
        settings    TEXT NOT NULL,
        created_at  TEXT NOT NULL,
        PRIMARY KEY (bot_id, plugin)
    );
    "#,
    // 23: whether a bot ever had a plugin. What it read through one stays in
    // its conversation, also once the plugin is taken away.
    r#"
    ALTER TABLE bots ADD COLUMN had_plugins INTEGER NOT NULL DEFAULT 0;
    UPDATE bots SET had_plugins = 1 WHERE id IN (SELECT bot_id FROM bot_plugins);
    "#,
];

/// The schema version this build writes.
pub const LATEST: i64 = MIGRATIONS.len() as i64;

pub fn run(conn: &mut Connection) -> Result<()> {
    let current: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .context("read schema version")?;
    if current > LATEST {
        bail!(
            "the database has schema version {current}, but this orcd only knows up to {LATEST}; \
             it was written by a newer orcd"
        );
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let version = index as i64 + 1;
        let tx = crate::begin_write(conn).context("begin migration")?;
        tx.execute_batch(sql)
            .with_context(|| format!("apply migration {version}"))?;
        tx.pragma_update(None, "user_version", version)
            .context("record schema version")?;
        tx.commit()
            .with_context(|| format!("commit migration {version}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_a_fresh_database_and_is_idempotent() {
        let mut conn = Connection::open_in_memory().unwrap();
        run(&mut conn).unwrap();
        run(&mut conn).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, LATEST);
        conn.execute(
            "SELECT branch, base_ref, base_sha, workspace_kind, workspace_state, workspace_note,
                 model, permission_mode, config_options, context_used, context_window, commands, commands_at, done_at
             FROM sessions",
            [],
        )
        .unwrap();
        conn.execute(
            "SELECT message_id, position, session_id, mime_type, data FROM conversation_attachments",
            [],
        )
        .unwrap();
    }

    #[test]
    fn latest_commands_uses_its_index() {
        let mut conn = Connection::open_in_memory().unwrap();
        run(&mut conn).unwrap();
        let mut plan = conn
            .prepare(&format!(
                "EXPLAIN QUERY PLAN {}",
                crate::sessions::LATEST_COMMANDS_SQL
            ))
            .unwrap();
        let steps: Vec<String> = plan
            .query_map(["claude-code", "p"], |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            steps.iter().any(|s| s.contains("sessions_by_commands")),
            "{steps:?}"
        );
    }

    #[test]
    fn renames_saved_opencode_modes() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 0).unwrap();
        for (index, sql) in MIGRATIONS.iter().enumerate().take(6) {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", index as i64 + 1)
                .unwrap();
        }
        let insert = "INSERT INTO sessions (id, project_id, number, harness, workspace_path,
                activity_state, created_at, updated_at, last_activity_at,
                permission_mode, config_options)
            VALUES (?1, 'p', ?2, ?3, '/w', 'idle', 't', 't', 't', ?4, ?5)";
        let catalog = r#"{"currentValue":"ao-bypass","options":[{"value":"ao-default"}]}"#;
        conn.execute(insert, ("p-1", 1, "opencode", "ao-bypass", catalog))
            .unwrap();
        conn.execute(insert, ("p-2", 2, "claude-code", "ao-bypass", catalog))
            .unwrap();
        run(&mut conn).unwrap();
        let row = |id: &str| -> (String, String) {
            conn.query_row(
                "SELECT permission_mode, config_options FROM sessions WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
        };
        assert_eq!(
            row("p-1"),
            (
                "orc-bypass".to_string(),
                r#"{"currentValue":"orc-bypass","options":[{"value":"orc-default"}]}"#.to_string()
            )
        );
        assert_eq!(row("p-2"), ("ao-bypass".to_string(), catalog.to_string()));
    }

    #[test]
    fn refuses_a_newer_schema() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", LATEST + 1)
            .unwrap();
        let err = run(&mut conn).unwrap_err();
        assert!(err.to_string().contains("newer orcd"), "{err}");
    }
}
