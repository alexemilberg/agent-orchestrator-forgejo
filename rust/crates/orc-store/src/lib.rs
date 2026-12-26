//! SQLite storage for the Rust daemon.
//!
//! One connection behind a mutex, used from Tokio's blocking pool. Every
//! write that clients should hear about appends a row to `change_log` in the
//! same transaction, and the committed event is broadcast to live
//! subscribers while the connection lock is still held. That keeps the live
//! stream in `seq` order, which the SSE endpoint relies on to drop
//! duplicates between replay and live delivery.

pub mod bots;
pub mod conversation;
pub mod device_tokens;
mod migrations;
pub mod pull_requests;
pub mod schedules;
pub mod sessions;

use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, SecondsFormat, SubsecRound, Utc};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;

pub use migrations::LATEST as SCHEMA_VERSION;

/// Live events buffered per subscriber before it is considered too slow and
/// cut off (it replays from its cursor when it reconnects). Same as the Go
/// daemon's live buffer.
pub const LIVE_BUFFER: usize = 1024;

/// A project registration row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRecord {
    pub id: String,
    pub path: String,
    pub display_name: String,
    /// `single_repo` for now; `workspace` and `scratch` exist in the Go daemon.
    pub kind: String,
    pub repo_origin_url: String,
    /// Explicit session prefix; empty means derived from the id.
    pub session_prefix: String,
    pub registered_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
}

/// A committed change, as sent on `GET /api/v1/events`. Same JSON shape as
/// the Go daemon's `cdc.Event`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeEvent {
    pub seq: i64,
    pub project_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(rename = "type")]
    pub event_type: String,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
}

/// A change to record alongside a write.
#[derive(Debug, Clone)]
pub struct NewEvent {
    pub project_id: String,
    pub session_id: Option<String>,
    pub event_type: &'static str,
    pub payload: Value,
}

#[derive(Clone)]
pub struct Store {
    inner: Arc<Inner>,
}

struct Inner {
    conn: Mutex<Connection>,
    live: broadcast::Sender<ChangeEvent>,
}

impl Store {
    /// Opens (creating if needed) the database file and migrates it.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        // It holds chats and bots' tokens. SQLite gives its other files the
        // same permissions.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                .with_context(|| format!("make {} private", path.display()))?;
        }
        // Before any other statement. A daemon that just released this file
        // can still be checkpointing WAL, and the next open's first pragma
        // then fails at once with "database is locked" unless a busy timeout
        // is already set. The test that restarts a daemon on the same home
        // hits that race.
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .context("set busy timeout")?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .context("enable WAL")?;
        Self::init(conn)
    }

    /// A private in-memory database, for tests.
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory().context("open in-memory database")?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", "ON")
            .context("enable foreign keys")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .context("set busy timeout")?;
        migrations::run(&mut conn)?;
        let (live, _) = broadcast::channel(LIVE_BUFFER);
        Ok(Self {
            inner: Arc::new(Inner {
                conn: Mutex::new(conn),
                live,
            }),
        })
    }

    /// Live changes committed from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<ChangeEvent> {
        self.inner.live.subscribe()
    }

    async fn with_conn<R, F>(&self, f: F) -> Result<R>
    where
        R: Send + 'static,
        F: FnOnce(&mut Connection, &broadcast::Sender<ChangeEvent>) -> Result<R> + Send + 'static,
    {
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = inner
                .conn
                .lock()
                .map_err(|_| anyhow!("the store lock is poisoned"))?;
            f(&mut conn, &inner.live)
        })
        .await
        .context("store task failed")?
    }

    /// Runs `f` in one transaction. The events it returns are recorded in the
    /// same transaction and broadcast after the commit, in order.
    pub async fn write<R, F>(&self, f: F) -> Result<(R, Vec<ChangeEvent>)>
    where
        R: Send + 'static,
        F: FnOnce(&Connection) -> Result<(R, Vec<NewEvent>)> + Send + 'static,
    {
        self.with_conn(move |conn, live| {
            let tx = begin_write(conn)?;
            let (value, events) = f(&tx)?;
            let changes = events
                .into_iter()
                .map(|event| insert_event(&tx, event))
                .collect::<Result<Vec<_>>>()?;
            tx.commit().context("commit")?;
            for change in &changes {
                let _ = live.send(change.clone());
            }
            Ok((value, changes))
        })
        .await
    }

    /// Runs `f` against the connection, for reads.
    pub async fn read<R, F>(&self, f: F) -> Result<R>
    where
        R: Send + 'static,
        F: FnOnce(&Connection) -> Result<R> + Send + 'static,
    {
        self.with_conn(move |conn, _| f(conn)).await
    }

    /// Active projects (or archived ones), ordered by id.
    pub async fn list_projects(&self, archived: bool) -> Result<Vec<ProjectRecord>> {
        self.with_conn(move |conn, _| {
            let sql = if archived {
                "SELECT * FROM projects WHERE archived_at IS NOT NULL ORDER BY id"
            } else {
                "SELECT * FROM projects WHERE archived_at IS NULL ORDER BY id"
            };
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map([], project_from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .context("list projects")
        })
        .await
    }

    /// A project by id, archived or not.
    pub async fn get_project(&self, id: &str) -> Result<Option<ProjectRecord>> {
        let id = id.to_string();
        self.with_conn(move |conn, _| {
            conn.query_row(
                "SELECT * FROM projects WHERE id = ?1",
                [&id],
                project_from_row,
            )
            .optional()
            .context("get project")
        })
        .await
    }

    /// Inserts a project, or re-registers an archived one with the same id,
    /// and records `event`.
    pub async fn upsert_project(
        &self,
        record: ProjectRecord,
        event: NewEvent,
    ) -> Result<ChangeEvent> {
        self.with_conn(move |conn, live| {
            let tx = begin_write(conn)?;
            tx.execute(
                "INSERT INTO projects
                     (id, path, display_name, kind, repo_origin_url, session_prefix, registered_at, archived_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL)
                 ON CONFLICT(id) DO UPDATE SET
                     path = excluded.path,
                     display_name = excluded.display_name,
                     kind = excluded.kind,
                     repo_origin_url = excluded.repo_origin_url,
                     session_prefix = excluded.session_prefix,
                     registered_at = excluded.registered_at,
                     archived_at = NULL",
                params![
                    record.id,
                    record.path,
                    record.display_name,
                    record.kind,
                    record.repo_origin_url,
                    record.session_prefix,
                    format_time(record.registered_at),
                ],
            )
            .context("save project")?;
            let change = insert_event(&tx, event)?;
            tx.commit().context("commit project")?;
            let _ = live.send(change.clone());
            Ok(change)
        })
        .await
    }

    /// Archives an active project and records `event`. `None` when there is
    /// no active project with that id.
    pub async fn archive_project(
        &self,
        id: &str,
        at: DateTime<Utc>,
        event: NewEvent,
    ) -> Result<Option<ChangeEvent>> {
        let id = id.to_string();
        self.with_conn(move |conn, live| {
            let tx = begin_write(conn)?;
            let changed = tx
                .execute(
                    "UPDATE projects SET archived_at = ?2 WHERE id = ?1 AND archived_at IS NULL",
                    params![id, format_time(at)],
                )
                .context("archive project")?;
            if changed == 0 {
                return Ok(None);
            }
            let change = insert_event(&tx, event)?;
            tx.commit().context("commit project removal")?;
            let _ = live.send(change.clone());
            Ok(Some(change))
        })
        .await
    }

    /// Up to `limit` changes after `after`, oldest first.
    pub async fn events_after(&self, after: i64, limit: usize) -> Result<Vec<ChangeEvent>> {
        self.with_conn(move |conn, _| {
            let mut stmt = conn.prepare(
                "SELECT seq, project_id, session_id, event_type, payload, created_at
                 FROM change_log WHERE seq > ?1 ORDER BY seq LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![after, limit as i64], event_from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .context("read change log")
        })
        .await
    }

    /// The newest change's `seq`, or 0 when there are none.
    pub async fn latest_seq(&self) -> Result<i64> {
        self.with_conn(|conn, _| {
            conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM change_log", [], |r| {
                r.get(0)
            })
            .context("read latest change")
        })
        .await
    }
}

/// A write transaction that takes the database's write lock up front.
///
/// A deferred transaction that reads before it writes cannot wait for another
/// connection's write under WAL: SQLite answers "database is locked" at once,
/// without the busy timeout. Another connection does write while a daemon
/// starts on a home whose previous daemon's chat tasks are still finishing
/// (a restart), so the first write there failed now and then. `BEGIN
/// IMMEDIATE` waits for the lock like any other statement.
pub(crate) fn begin_write(conn: &mut Connection) -> rusqlite::Result<Transaction<'_>> {
    conn.transaction_with_behavior(TransactionBehavior::Immediate)
}

fn insert_event(tx: &Connection, event: NewEvent) -> Result<ChangeEvent> {
    // Stored with microsecond precision; truncate here too, so a live event
    // and its replayed copy are identical.
    let created_at = Utc::now().trunc_subsecs(6);
    tx.execute(
        "INSERT INTO change_log (project_id, session_id, event_type, payload, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            event.project_id,
            event.session_id,
            event.event_type,
            event.payload.to_string(),
            format_time(created_at),
        ],
    )
    .context("record change")?;
    Ok(ChangeEvent {
        seq: tx.last_insert_rowid(),
        project_id: event.project_id,
        session_id: event.session_id,
        event_type: event.event_type.to_string(),
        payload: event.payload,
        created_at,
    })
}

pub(crate) fn format_time(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Micros, true)
}

pub(crate) fn parse_time(raw: &str) -> rusqlite::Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|err| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
        })
}

fn project_from_row(row: &Row<'_>) -> rusqlite::Result<ProjectRecord> {
    let archived: Option<String> = row.get("archived_at")?;
    Ok(ProjectRecord {
        id: row.get("id")?,
        path: row.get("path")?,
        display_name: row.get("display_name")?,
        kind: row.get("kind")?,
        repo_origin_url: row.get("repo_origin_url")?,
        session_prefix: row.get("session_prefix")?,
        registered_at: parse_time(&row.get::<_, String>("registered_at")?)?,
        archived_at: archived.as_deref().map(parse_time).transpose()?,
    })
}

fn event_from_row(row: &Row<'_>) -> rusqlite::Result<ChangeEvent> {
    let payload: String = row.get(4)?;
    Ok(ChangeEvent {
        seq: row.get(0)?,
        project_id: row.get(1)?,
        session_id: row.get(2)?,
        event_type: row.get(3)?,
        payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
        created_at: parse_time(&row.get::<_, String>(5)?)?,
    })
}

/// After the state directory moved from `from` to `to`: points every chat
/// whose workspace was under `from` at the same place under `to`. Opens the
/// database itself (and migrates it), so no daemon may have it open. Returns
/// how many chats changed.
pub fn rebase_workspace_paths(db: &Path, from: &Path, to: &Path) -> Result<usize> {
    let mut conn = Connection::open(db).with_context(|| format!("open {}", db.display()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .context("set busy timeout")?;
    migrations::run(&mut conn)?;
    let tx = begin_write(&mut conn)?;
    let rows = {
        let mut stmt = tx.prepare("SELECT id, workspace_path FROM sessions")?;
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut changed = 0;
    for (id, workspace) in rows {
        let Ok(rest) = Path::new(&workspace).strip_prefix(from) else {
            continue;
        };
        let moved = to.join(rest);
        tx.execute(
            "UPDATE sessions SET workspace_path = ?1 WHERE id = ?2",
            params![moved.to_string_lossy(), id],
        )?;
        changed += 1;
    }
    tx.commit().context("commit")?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(id: &str, path: &str) -> ProjectRecord {
        ProjectRecord {
            id: id.into(),
            path: path.into(),
            display_name: id.into(),
            kind: "single_repo".into(),
            repo_origin_url: String::new(),
            session_prefix: String::new(),
            registered_at: Utc::now(),
            archived_at: None,
        }
    }

    fn event(project: &str, kind: &'static str) -> NewEvent {
        NewEvent {
            project_id: project.into(),
            session_id: None,
            event_type: kind,
            payload: json!({ "projectId": project }),
        }
    }

    #[tokio::test]
    async fn upsert_get_list_archive() {
        let store = Store::open_in_memory().unwrap();
        store
            .upsert_project(record("b", "/b"), event("b", "project_created"))
            .await
            .unwrap();
        store
            .upsert_project(record("a", "/a"), event("a", "project_created"))
            .await
            .unwrap();

        let ids: Vec<_> = store
            .list_projects(false)
            .await
            .unwrap()
            .into_iter()
            .map(|p| p.id)
            .collect();
        assert_eq!(ids, ["a", "b"], "ordered by id");

        let removed = store
            .archive_project("a", Utc::now(), event("a", "project_removed"))
            .await
            .unwrap();
        assert!(removed.is_some());
        assert!(
            store
                .archive_project("a", Utc::now(), event("a", "project_removed"))
                .await
                .unwrap()
                .is_none(),
            "archiving twice is a no-op"
        );

        assert_eq!(store.list_projects(false).await.unwrap().len(), 1);
        let archived = store.list_projects(true).await.unwrap();
        assert_eq!(archived.len(), 1);
        assert!(archived[0].archived_at.is_some());

        // Re-registering an archived id brings it back.
        store
            .upsert_project(record("a", "/a2"), event("a", "project_created"))
            .await
            .unwrap();
        let a = store.get_project("a").await.unwrap().unwrap();
        assert_eq!(a.path, "/a2");
        assert_eq!(a.archived_at, None);
    }

    #[tokio::test]
    async fn events_are_numbered_replayable_and_broadcast_in_order() {
        let store = Store::open_in_memory().unwrap();
        let mut live = store.subscribe();
        assert_eq!(store.latest_seq().await.unwrap(), 0);

        let first = store
            .upsert_project(record("a", "/a"), event("a", "project_created"))
            .await
            .unwrap();
        let second = store
            .archive_project("a", Utc::now(), event("a", "project_removed"))
            .await
            .unwrap()
            .unwrap();
        assert!(second.seq > first.seq);
        assert_eq!(store.latest_seq().await.unwrap(), second.seq);

        assert_eq!(live.recv().await.unwrap(), first);
        assert_eq!(live.recv().await.unwrap(), second);

        let replay = store.events_after(0, 10).await.unwrap();
        assert_eq!(replay.len(), 2);
        assert_eq!(replay[0].event_type, "project_created");
        assert_eq!(replay[0].payload, json!({ "projectId": "a" }));
        assert_eq!(replay[0].created_at, first.created_at);
        assert_eq!(
            store.events_after(first.seq, 10).await.unwrap(),
            vec![second.clone()]
        );
        assert!(store.events_after(second.seq, 10).await.unwrap().is_empty());
        assert_eq!(
            store.events_after(0, 1).await.unwrap().len(),
            1,
            "limit applies"
        );
    }

    #[test]
    fn event_json_matches_the_go_shape() {
        let e = ChangeEvent {
            seq: 3,
            project_id: "p".into(),
            session_id: None,
            event_type: "project_created".into(),
            payload: json!({}),
            created_at: Utc::now(),
        };
        let v = serde_json::to_value(&e).unwrap();
        for key in ["seq", "projectId", "type", "payload", "createdAt"] {
            assert!(v.get(key).is_some(), "missing {key}");
        }
        assert!(
            v.get("sessionId").is_none(),
            "sessionId is omitted when empty"
        );
    }

    #[tokio::test]
    async fn file_database_persists_across_opens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("orc.db");
        {
            let store = Store::open(&path).unwrap();
            store
                .upsert_project(record("a", "/a"), event("a", "project_created"))
                .await
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.list_projects(false).await.unwrap().len(), 1);
        assert_eq!(store.latest_seq().await.unwrap(), 1);
    }
}
